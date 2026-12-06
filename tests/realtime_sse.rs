use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use k8s_openapi::api::core::v1::{Service, ServiceSpec};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::runtime::watcher::Event as WatcherEvent;
use rust_k8s_tailscale_panel::config::{ConfigOverrides, TailscaleConfig};
use rust_k8s_tailscale_panel::domain::service::summarize_service;
use rust_k8s_tailscale_panel::k8s::watcher::{EventHub, PanelEvent, map_watcher_event};
use rust_k8s_tailscale_panel::{AppConfig, AppState, ReadinessState, build_router};
use serde_json::Value;
use tower::ServiceExt;

fn make_svc(namespace: &str, name: &str) -> Service {
    Service {
        metadata: ObjectMeta {
            namespace: Some(namespace.to_owned()),
            name: Some(name.to_owned()),
            ..Default::default()
        },
        spec: Some(ServiceSpec {
            type_: Some("ClusterIP".to_owned()),
            cluster_ip: Some("10.96.5.10".to_owned()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

async fn read_sse_until(body: &mut Body, needle: &str) -> String {
    let mut collected = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);

    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(250), body.frame()).await {
            Ok(Some(Ok(frame))) => {
                if let Ok(bytes) = frame.into_data() {
                    collected.push_str(&String::from_utf8_lossy(&bytes));
                    if collected.contains(needle) {
                        return collected;
                    }
                }
            }
            Ok(Some(Err(err))) => panic!("SSE stream error: {err}"),
            Ok(None) => break,
            Err(_) => continue,
        }
    }
    collected
}

#[tokio::test]
async fn sse_stream_delivers_service_upsert_and_delete() {
    let hub = Arc::new(EventHub::new());
    let state = AppState::new(
        AppConfig::default(),
        ReadinessState::Ready {
            discovery_scope: "cluster".to_owned(),
        },
    )
    .with_event_hub(hub.clone());
    let app = build_router(state);

    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/events")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let content_type = res
        .headers()
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(content_type.starts_with("text/event-stream"));

    let mut body = res.into_body();
    let summary = summarize_service(&make_svc("apps", "grafana"), &TailscaleConfig::default());
    hub.publish(PanelEvent::ServiceUpsert(Box::new(summary)));
    hub.publish(PanelEvent::ServiceDelete {
        namespace: "apps".to_owned(),
        name: "old-app".to_owned(),
    });

    let stream_text = read_sse_until(&mut body, "old-app").await;
    assert!(stream_text.contains("event: service_upsert"));
    assert!(stream_text.contains("grafana"));
    assert!(stream_text.contains("event: service_delete"));
    assert!(stream_text.contains("old-app"));
}

#[tokio::test]
async fn sse_stream_emits_heartbeat_when_idle() {
    let cfg = AppConfig::load_from_sources(
        None,
        &Default::default(),
        Some(ConfigOverrides {
            sse_heartbeat_ms: Some(1000),
            ..Default::default()
        }),
    )
    .unwrap();

    let hub = Arc::new(EventHub::new());
    let state = AppState::new(
        cfg,
        ReadinessState::Ready {
            discovery_scope: "cluster".to_owned(),
        },
    )
    .with_event_hub(hub.clone());
    let app = build_router(state);

    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/events")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let mut body = res.into_body();
    let stream_text = read_sse_until(&mut body, "event: heartbeat").await;
    assert!(stream_text.contains("event: heartbeat"));
}

#[test]
fn watcher_filter_suppresses_excluded_namespaces() {
    let ts_cfg = TailscaleConfig::default();
    let excluded = vec!["kube-system".to_owned()];

    let ignored_apply = map_watcher_event(
        WatcherEvent::Apply(make_svc("kube-system", "coredns")),
        &ts_cfg,
        &excluded,
    );
    assert!(ignored_apply.is_empty());

    let ignored_delete = map_watcher_event(
        WatcherEvent::Delete(make_svc("kube-system", "coredns")),
        &ts_cfg,
        &excluded,
    );
    assert!(ignored_delete.is_empty());

    let visible_apply = map_watcher_event(
        WatcherEvent::Apply(make_svc("apps", "grafana")),
        &ts_cfg,
        &excluded,
    );
    assert_eq!(visible_apply.len(), 1);
    assert!(matches!(visible_apply[0], PanelEvent::ServiceUpsert(_)));

    let init_done = map_watcher_event(WatcherEvent::InitDone, &ts_cfg, &excluded);
    assert_eq!(init_done, vec![PanelEvent::Resync]);
}

#[tokio::test]
async fn lagged_subscriber_receives_resync_event() {
    let hub = Arc::new(EventHub::with_capacity(2));
    let state = AppState::new(
        AppConfig::default(),
        ReadinessState::Ready {
            discovery_scope: "cluster".to_owned(),
        },
    )
    .with_event_hub(hub.clone());
    let app = build_router(state);

    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/events")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let mut body = res.into_body();
    // Overflow capacity (2) so the subscriber lags and triggers `event: resync`.
    for idx in 0..8 {
        let summary = summarize_service(
            &make_svc("apps", &format!("svc-{idx}")),
            &TailscaleConfig::default(),
        );
        hub.publish(PanelEvent::ServiceUpsert(Box::new(summary)));
    }

    let stream_text = read_sse_until(&mut body, "event: resync").await;
    assert!(stream_text.contains("event: resync"));
}

#[tokio::test]
async fn disabled_sse_config_reflected_in_public_config_and_events_endpoint() {
    let cfg = AppConfig::load_from_sources(
        None,
        &Default::default(),
        Some(ConfigOverrides {
            sse_enabled: Some(false),
            ..Default::default()
        }),
    )
    .unwrap();

    let hub = Arc::new(EventHub::new());
    let state = AppState::new(
        cfg,
        ReadinessState::Ready {
            discovery_scope: "cluster".to_owned(),
        },
    )
    .with_event_hub(hub.clone());
    let app = build_router(state);

    let cfg_res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cfg_res.status(), StatusCode::OK);
    let cfg_json: Value =
        serde_json::from_slice(&cfg_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(cfg_json["sse_enabled"], false);

    let ev_res = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/events")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ev_res.status(), StatusCode::SERVICE_UNAVAILABLE);
}
