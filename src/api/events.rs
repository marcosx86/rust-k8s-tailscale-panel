use std::convert::Infallible;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, Sse};
use futures::Stream;
use futures::stream;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{Interval, MissedTickBehavior, interval};

use crate::api::AppState;
use crate::error::AppError;
use crate::k8s::watcher::PanelEvent;

struct StreamCursor {
    rx: tokio::sync::broadcast::Receiver<PanelEvent>,
    heartbeat: Interval,
}

/// `GET /api/v1/events`: Server-Sent Events stream delivering live Kubernetes Service updates.
#[utoipa::path(
    get,
    path = "/api/v1/events",
    tag = "events",
    responses(
        (status = 200, description = "Server-Sent Events stream (text/event-stream)", content_type = "text/event-stream"),
        (status = 503, description = "SSE disabled or event hub unavailable", body = crate::error::ApiErrorResponse)
    )
)]
pub async fn stream_events(
    State(state): State<AppState>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, AppError> {
    if !state.config.ui.sse_enabled {
        return Err(AppError::NotReady(
            "real-time SSE event stream is disabled by configuration".to_owned(),
        ));
    }

    let hub = state
        .event_hub
        .as_ref()
        .ok_or_else(|| AppError::NotReady("SSE event hub is not initialized".to_owned()))?;

    let heartbeat_ms = state.config.ui.sse_heartbeat_ms;
    let mut heartbeat = interval(Duration::from_millis(heartbeat_ms));
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // Skip immediate first tick so idle heartbeats fire after `heartbeat_ms`.
    heartbeat.tick().await;

    let cursor = StreamCursor {
        rx: hub.subscribe(),
        heartbeat,
    };

    let event_stream = stream::unfold(cursor, |mut state| async move {
        loop {
            tokio::select! {
                recv = state.rx.recv() => {
                    match recv {
                        Ok(panel_event) => {
                            if let Some(sse_event) = encode_panel_event(&panel_event) {
                                return Some((Ok(sse_event), state));
                            }
                        }
                        Err(RecvError::Lagged(_)) => {
                            let ev = Event::default().event("resync").data("{}");
                            return Some((Ok(ev), state));
                        }
                        Err(RecvError::Closed) => return None,
                    }
                }
                _ = state.heartbeat.tick() => {
                    let ev = Event::default().event("heartbeat").data("{}");
                    return Some((Ok(ev), state));
                }
            }
        }
    });

    Ok(Sse::new(event_stream))
}

fn encode_panel_event(panel_event: &PanelEvent) -> Option<Event> {
    match panel_event {
        PanelEvent::ServiceUpsert(summary) => serde_json::to_string(summary)
            .ok()
            .map(|data| Event::default().event("service_upsert").data(data)),
        PanelEvent::ServiceDelete { namespace, name } => {
            let data = json!({ "namespace": namespace, "name": name }).to_string();
            Some(Event::default().event("service_delete").data(data))
        }
        PanelEvent::Resync => Some(Event::default().event("resync").data("{}")),
    }
}
