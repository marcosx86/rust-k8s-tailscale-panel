use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

use crate::api::AppState;

/// Readiness state tracked by the application for `/readyz`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadinessState {
    Ready { discovery_scope: String },
    NotReady { reason: String },
}

#[derive(Debug, Serialize)]
struct HealthzResponse {
    status: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum ReadyzResponse {
    Ready {
        status: &'static str,
        discovery_scope: String,
    },
    NotReady {
        status: &'static str,
        reason: String,
    },
}

/// `GET /healthz`: Liveness probe returning `200 OK` whenever the HTTP server is responsive.
pub async fn healthz() -> impl IntoResponse {
    (StatusCode::OK, Json(HealthzResponse { status: "ok" }))
}

/// `GET /readyz`: Readiness probe returning `200 OK` when ready or `503 Service Unavailable`.
pub async fn readyz(State(state): State<AppState>) -> Response {
    let guard = state.readiness.read().await;
    match &*guard {
        ReadinessState::Ready { discovery_scope } => (
            StatusCode::OK,
            Json(ReadyzResponse::Ready {
                status: "ready",
                discovery_scope: discovery_scope.clone(),
            }),
        )
            .into_response(),
        ReadinessState::NotReady { reason } => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ReadyzResponse::NotReady {
                status: "not_ready",
                reason: reason.clone(),
            }),
        )
            .into_response(),
    }
}
