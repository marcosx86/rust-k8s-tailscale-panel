use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use k8s_openapi::api::core::v1::{
    LoadBalancerIngress, LoadBalancerStatus, Service, ServicePort, ServiceSpec, ServiceStatus,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use rust_k8s_tailscale_panel::api::openapi::export_openapi_json;
use rust_k8s_tailscale_panel::domain::service::{
    DiscoveryScope, ServiceListResult, filter_and_sort_services,
};
use rust_k8s_tailscale_panel::domain::tailscale::TailscaleServiceManager;
use rust_k8s_tailscale_panel::k8s::repository::{ServiceMutation, ServiceRepository};
use rust_k8s_tailscale_panel::{AppConfig, AppError, AppState, ReadinessState, build_router};
use serde_json::{Value, json};
use tokio::sync::RwLock;
use tower::ServiceExt;

struct ApiMockRepo {
    services: RwLock<HashMap<(String, String), Service>>,
}

impl ApiMockRepo {
    fn new(initial: Vec<Service>) -> Self {
        let mut map = HashMap::new();
        for svc in initial {
            let ns = svc.metadata.namespace.clone().unwrap_or_default();
            let name = svc.metadata.name.clone().unwrap_or_default();
            map.insert((ns, name), svc);
        }
        Self {
            services: RwLock::new(map),
        }
    }

    async fn simulate_operator_ready(&self, namespace: &str, name: &str, hostname: &str) {
        let mut guard = self.services.write().await;
        if let Some(svc) = guard.get_mut(&(namespace.to_owned(), name.to_owned())) {
            svc.status = Some(ServiceStatus {
                load_balancer: Some(LoadBalancerStatus {
                    ingress: Some(vec![LoadBalancerIngress {
                        hostname: Some(hostname.to_owned()),
                        ip: Some("100.64.9.10".to_owned()),
                        ..Default::default()
                    }]),
                }),
                ..Default::default()
            });
        }
    }
}

#[async_trait]
impl ServiceRepository for ApiMockRepo {
    async fn list_services(&self) -> Result<ServiceListResult, AppError> {
        let all: Vec<Service> = self.services.read().await.values().cloned().collect();
        Ok(ServiceListResult {
            discovery_scope: DiscoveryScope::Cluster,
            namespaces: Vec::new(),
            warnings: Vec::new(),
            services: filter_and_sort_services(all, &[]),
        })
    }

    async fn get_service(&self, namespace: &str, name: &str) -> Result<Service, AppError> {
        self.services
            .read()
            .await
            .get(&(namespace.to_owned(), name.to_owned()))
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("service {namespace}/{name} not found")))
    }

    async fn mutate_service(
        &self,
        namespace: &str,
        name: &str,
        mutation: &ServiceMutation,
    ) -> Result<Service, AppError> {
        let mut guard = self.services.write().await;
        let key = (namespace.to_owned(), name.to_owned());
        if !guard.contains_key(&key) {
            return Err(AppError::NotFound(format!(
                "service {namespace}/{name} not found"
            )));
        }
        let updated = match mutation {
            ServiceMutation::Replace(svc) => (**svc).clone(),
            ServiceMutation::MergePatch(_) => {
                return Err(AppError::Internal("merge patch unsupported".to_owned()));
            }
        };
        guard.insert(key, updated.clone());
        Ok(updated)
    }

    async fn check_readiness(&self) -> Result<DiscoveryScope, AppError> {
        Ok(DiscoveryScope::Cluster)
    }
}

fn make_svc(
    namespace: &str,
    name: &str,
    svc_type: &str,
    lb_class: Option<&str>,
    port: i32,
) -> Service {
    Service {
        metadata: ObjectMeta {
            namespace: Some(namespace.to_owned()),
            name: Some(name.to_owned()),
            resource_version: Some("10".to_owned()),
            ..Default::default()
        },
        spec: Some(ServiceSpec {
            type_: Some(svc_type.to_owned()),
            cluster_ip: Some("10.96.10.1".to_owned()),
            load_balancer_class: lb_class.map(str::to_owned),
            ports: Some(vec![ServicePort {
                name: Some("http".to_owned()),
                port,
                protocol: Some("TCP".to_owned()),
                ..Default::default()
            }]),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn build_test_app() -> (axum::Router, Arc<ApiMockRepo>) {
    let repo = Arc::new(ApiMockRepo::new(vec![
        make_svc("default", "kubernetes", "ClusterIP", None, 443),
        make_svc("apps", "grafana", "ClusterIP", None, 80),
        make_svc("media", "jellyfin", "LoadBalancer", Some("tailscale"), 8096),
    ]));
    let cfg = AppConfig::default();
    let mgr = Arc::new(TailscaleServiceManager::new(
        repo.clone(),
        cfg.tailscale.clone(),
    ));
    let state = AppState::with_manager(
        cfg,
        ReadinessState::Ready {
            discovery_scope: "cluster".to_owned(),
        },
        mgr,
    );
    (build_router(state), repo)
}

#[tokio::test]
async fn get_config_returns_public_ui_settings() {
    let (app, _) = build_test_app();
    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["load_balancer_class"], "tailscale");
    assert_eq!(
        json["previous_type_annotation"],
        "tailscale-panel.io/previous-type"
    );
    assert_eq!(json["poll_interval_ms"], 2000);
    assert_eq!(json["poll_timeout_ms"], 120_000);
}

#[tokio::test]
async fn list_services_supports_namespace_search_and_tailscale_only_filters() {
    let (app, _) = build_test_app();

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/services")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let all: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(all["total"], 3);
    assert_eq!(all["discovery_scope"], "cluster");

    let res_ns = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/services?namespace=apps")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let ns_json: Value =
        serde_json::from_slice(&res_ns.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(ns_json["total"], 1);
    assert_eq!(ns_json["services"][0]["name"], "grafana");

    let res_search = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/services?search=GRAF")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let search_json: Value =
        serde_json::from_slice(&res_search.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(search_json["total"], 1);
    assert_eq!(search_json["services"][0]["name"], "grafana");

    let res_ts = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/services?tailscale_only=true")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let ts_json: Value =
        serde_json::from_slice(&res_ts.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(ts_json["total"], 1);
    assert_eq!(ts_json["services"][0]["name"], "jellyfin");
}

#[tokio::test]
async fn get_single_service_validates_dns_1123_and_handles_not_found() {
    let (app, _) = build_test_app();

    let res_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/services/apps/grafana")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_ok.status(), StatusCode::OK);

    let res_404 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/services/apps/missing")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_404.status(), StatusCode::NOT_FOUND);
    let err_404: Value =
        serde_json::from_slice(&res_404.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(err_404["error"]["code"], "not_found");

    let res_400 = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/services/apps/Invalid_Name")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_400.status(), StatusCode::BAD_REQUEST);
    let err_400: Value =
        serde_json::from_slice(&res_400.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(err_400["error"]["code"], "invalid_identifier");
}

#[tokio::test]
async fn patch_tailscale_lifecycle_toggle_on_poll_ready_and_toggle_off() {
    let (app, repo) = build_test_app();

    let res_on = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/v1/services/apps/grafana/tailscale")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "enabled": true }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_on.status(), StatusCode::OK);
    let on_json: Value =
        serde_json::from_slice(&res_on.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(on_json["service_type"], "LoadBalancer");
    assert_eq!(on_json["load_balancer_class"], "tailscale");
    assert_eq!(on_json["sync_state"], "pending");

    repo.simulate_operator_ready("apps", "grafana", "apps-grafana.tailnet-abc.ts.net")
        .await;

    let res_poll = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/services/apps/grafana")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_poll.status(), StatusCode::OK);
    let poll_json: Value =
        serde_json::from_slice(&res_poll.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(poll_json["sync_state"], "ready");
    assert_eq!(
        poll_json["external_urls"][0]["url"],
        "http://apps-grafana.tailnet-abc.ts.net"
    );

    let res_off = app
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/v1/services/apps/grafana/tailscale")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "enabled": false }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_off.status(), StatusCode::OK);
    let off_json: Value =
        serde_json::from_slice(&res_off.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(off_json["service_type"], "ClusterIP");
    assert_eq!(off_json["sync_state"], "disabled");
}

#[tokio::test]
async fn patch_guardrail_returns_409_structured_error_envelope() {
    let (app, _) = build_test_app();

    let res = app
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/v1/services/default/kubernetes/tailscale")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "enabled": true }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::CONFLICT);
    let body: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["error"]["code"], "guardrail_blocked");
    assert_eq!(
        body["error"]["details"]["guard_reason"],
        "kubernetes_system_service"
    );
}

#[tokio::test]
async fn openapi_endpoint_matches_committed_snapshot() {
    let (app, _) = build_test_app();

    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/openapi.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();

    let expected = export_openapi_json().unwrap();
    assert_eq!(body.trim(), expected.trim());

    let committed = include_str!("../openapi/openapi.json").replace("\r\n", "\n");
    assert_eq!(
        committed.trim_end(),
        expected.replace("\r\n", "\n").trim_end(),
        "openapi/openapi.json is out of sync; run `cargo run -- --export-openapi`"
    );
}
