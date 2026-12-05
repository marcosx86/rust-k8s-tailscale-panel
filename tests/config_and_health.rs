use std::collections::HashMap;
use std::path::PathBuf;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use rust_k8s_tailscale_panel::config::{ConfigOverrides, K8sMode, LogFormat};
use rust_k8s_tailscale_panel::{AppConfig, AppError, AppState, ReadinessState, build_router};
use serde_json::Value;
use tempfile::NamedTempFile;
use tower::ServiceExt;

#[test]
fn defaults_match_spec() {
    let cfg = AppConfig::default();
    assert_eq!(cfg.server.host, "0.0.0.0");
    assert_eq!(cfg.server.port, 8080);
    assert_eq!(cfg.log.level, "info");
    assert_eq!(cfg.log.format, LogFormat::Pretty);
    assert_eq!(cfg.kubernetes.mode, K8sMode::Auto);
    assert!(cfg.kubernetes.kubeconfig_path.is_none());
    assert!(cfg.kubernetes.context.is_none());
    assert!(cfg.kubernetes.namespaces.is_empty());
    assert!(cfg.kubernetes.exclude_namespaces.is_empty());
    assert_eq!(
        cfg.kubernetes.pod_namespace_path,
        PathBuf::from("/var/run/secrets/kubernetes.io/serviceaccount/namespace")
    );
    assert_eq!(cfg.tailscale.load_balancer_class, "tailscale");
    assert_eq!(
        cfg.tailscale.previous_type_annotation,
        "tailscale-panel.io/previous-type"
    );
    assert_eq!(
        cfg.tailscale.previous_node_ports_annotation,
        "tailscale-panel.io/previous-node-ports"
    );
    assert_eq!(cfg.ui.poll_interval_ms, 2000);
    assert_eq!(cfg.ui.poll_timeout_ms, 120_000);
    assert!(cfg.validate().is_ok());
}

#[test]
fn four_tier_config_precedence() {
    let mut file = NamedTempFile::new().expect("create temp toml");
    std::io::Write::write_all(
        &mut file,
        br#"
[server]
host = "127.0.0.1"
port = 9090

[log]
level = "debug"
format = "json"

[kubernetes]
mode = "kubeconfig"
namespaces = ["default"]
exclude_namespaces = ["kube-system"]
"#,
    )
    .expect("write temp toml");

    let mut env = HashMap::new();
    env.insert("TS_PANEL__SERVER__PORT".to_owned(), "7070".to_owned());
    env.insert(
        "TS_PANEL__KUBERNETES__NAMESPACES".to_owned(),
        "apps, media ".to_owned(),
    );

    let overrides = ConfigOverrides {
        port: Some(8888),
        ..Default::default()
    };

    let cfg = AppConfig::load_from_sources(Some(file.path()), &env, Some(overrides))
        .expect("load layered config");

    // Defaults -> TOML -> Env -> Overrides
    assert_eq!(cfg.server.host, "127.0.0.1"); // from TOML
    assert_eq!(cfg.server.port, 8888); // override beats env (7070) & TOML (9090)
    assert_eq!(cfg.log.level, "debug"); // from TOML
    assert_eq!(cfg.log.format, LogFormat::Json); // from TOML
    assert_eq!(cfg.kubernetes.mode, K8sMode::Kubeconfig); // from TOML
    assert_eq!(cfg.kubernetes.namespaces, vec!["apps", "media"]); // env beats TOML
    assert_eq!(cfg.kubernetes.exclude_namespaces, vec!["kube-system"]); // from TOML
    assert_eq!(cfg.ui.poll_interval_ms, 2000); // default preserved
}

#[test]
fn config_validation_rejects_invalid_values() {
    let mut zero_port = AppConfig::default();
    zero_port.server.port = 0;
    assert!(matches!(zero_port.validate(), Err(AppError::Config(_))));

    let mut low_poll = AppConfig::default();
    low_poll.ui.poll_interval_ms = 100;
    assert!(matches!(low_poll.validate(), Err(AppError::Config(_))));

    let mut bad_timeout = AppConfig::default();
    bad_timeout.ui.poll_interval_ms = 5000;
    bad_timeout.ui.poll_timeout_ms = 2000;
    assert!(matches!(bad_timeout.validate(), Err(AppError::Config(_))));

    let mut bad_ns = AppConfig::default();
    bad_ns.kubernetes.namespaces = vec!["Invalid_Namespace".to_owned()];
    assert!(matches!(bad_ns.validate(), Err(AppError::Config(_))));

    let mut dup_annotations = AppConfig::default();
    dup_annotations.tailscale.previous_node_ports_annotation =
        dup_annotations.tailscale.previous_type_annotation.clone();
    assert!(matches!(
        dup_annotations.validate(),
        Err(AppError::Config(_))
    ));
}

#[tokio::test]
async fn healthz_and_readyz_probe_contracts() {
    let state = AppState::new(
        AppConfig::default(),
        ReadinessState::Ready {
            discovery_scope: "cluster".to_owned(),
        },
    );
    let app = build_router(state.clone());

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["status"], "ok");

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/readyz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["status"], "ready");
    assert_eq!(json["discovery_scope"], "cluster");

    {
        let mut guard = state.readiness.write().await;
        *guard = ReadinessState::NotReady {
            reason: "kubeconfig missing".to_owned(),
        };
    }

    let res = app
        .oneshot(
            Request::builder()
                .uri("/readyz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["status"], "not_ready");
    assert_eq!(json["reason"], "kubeconfig missing");
}
