use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use k8s_openapi::api::core::v1::{Service, ServicePort, ServiceSpec};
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

struct AnnotationsMockRepo {
    services: RwLock<HashMap<(String, String), Service>>,
    mutations: AtomicUsize,
}

impl AnnotationsMockRepo {
    fn new(initial: Vec<Service>) -> Self {
        let mut map = HashMap::new();
        for svc in initial {
            let ns = svc.metadata.namespace.clone().unwrap_or_default();
            let name = svc.metadata.name.clone().unwrap_or_default();
            map.insert((ns, name), svc);
        }
        Self {
            services: RwLock::new(map),
            mutations: AtomicUsize::new(0),
        }
    }

    fn mutation_count(&self) -> usize {
        self.mutations.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ServiceRepository for AnnotationsMockRepo {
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
        self.mutations.fetch_add(1, Ordering::SeqCst);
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

fn make_svc(namespace: &str, name: &str, labels: BTreeMap<String, String>) -> Service {
    Service {
        metadata: ObjectMeta {
            namespace: Some(namespace.to_owned()),
            name: Some(name.to_owned()),
            labels: (!labels.is_empty()).then_some(labels),
            resource_version: Some("1".to_owned()),
            ..Default::default()
        },
        spec: Some(ServiceSpec {
            type_: Some("ClusterIP".to_owned()),
            cluster_ip: Some("10.96.1.20".to_owned()),
            ports: Some(vec![ServicePort {
                name: Some("http".to_owned()),
                port: 80,
                protocol: Some("TCP".to_owned()),
                ..Default::default()
            }]),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn build_test_app() -> (axum::Router, Arc<AnnotationsMockRepo>) {
    let mut proxy_labels = BTreeMap::new();
    proxy_labels.insert("tailscale.com/managed".to_owned(), "true".to_owned());

    let repo = Arc::new(AnnotationsMockRepo::new(vec![
        make_svc("default", "kubernetes", BTreeMap::new()),
        make_svc("tailscale", "ts-proxy", proxy_labels),
        make_svc("apps", "grafana", BTreeMap::new()),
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
async fn set_tailscale_annotations_persists_and_returns_structured_fields() {
    let (app, repo) = build_test_app();

    let res = app
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/v1/services/apps/grafana/annotations")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "hostname": "grafana-prod",
                        "proxy_group": "ingress-proxies",
                        "proxy_class": "prod-proxies"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["tailscale_hostname"], "grafana-prod");
    assert_eq!(body["proxy_group"], "ingress-proxies");
    assert_eq!(body["proxy_class"], "prod-proxies");
    assert_eq!(
        body["annotations"]["tailscale.com/hostname"],
        "grafana-prod"
    );
    assert_eq!(
        body["annotations"]["tailscale.com/proxy-group"],
        "ingress-proxies"
    );
    assert_eq!(
        body["annotations"]["tailscale.com/proxy-class"],
        "prod-proxies"
    );
    assert_eq!(repo.mutation_count(), 1);
}

#[tokio::test]
async fn partial_update_preserves_omitted_and_clears_null_or_empty() {
    let (app, repo) = build_test_app();

    app.clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/v1/services/apps/grafana/annotations")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "hostname": "grafana-prod",
                        "proxy_group": "ingress-proxies",
                        "proxy_class": "prod-proxies"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/v1/services/apps/grafana/annotations")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "proxy_group": null,
                        "proxy_class": "   "
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["tailscale_hostname"], "grafana-prod");
    assert!(body.get("proxy_group").is_none());
    assert!(body.get("proxy_class").is_none());
    assert_eq!(repo.mutation_count(), 2);

    // Repeating an identical partial patch is idempotent and performs no write.
    let res_idem = app
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/v1/services/apps/grafana/annotations")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "hostname": "grafana-prod" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_idem.status(), StatusCode::OK);
    assert_eq!(repo.mutation_count(), 2);
}

#[tokio::test]
async fn invalid_dns_1123_annotations_rejected_with_400() {
    let (app, repo) = build_test_app();

    for bad_value in ["My_App", "-leading-dash", "trailing-dash-", &"a".repeat(64)] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PATCH)
                    .uri("/api/v1/services/apps/grafana/annotations")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({ "hostname": bad_value }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let body: Value =
            serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["error"]["code"], "invalid_identifier");
    }

    assert_eq!(repo.mutation_count(), 0);
}

#[tokio::test]
async fn guarded_services_reject_annotation_updates_with_409() {
    let (app, repo) = build_test_app();

    for path in [
        "/api/v1/services/default/kubernetes/annotations",
        "/api/v1/services/tailscale/ts-proxy/annotations",
    ] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PATCH)
                    .uri(path)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({ "hostname": "blocked" }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(res.status(), StatusCode::CONFLICT);
        let body: Value =
            serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["error"]["code"], "guardrail_blocked");
    }

    assert_eq!(repo.mutation_count(), 0);
}

#[test]
fn openapi_snapshot_includes_annotations_endpoint() {
    let generated = export_openapi_json().unwrap();
    let doc: Value = serde_json::from_str(&generated).unwrap();
    assert!(
        doc["paths"]["/api/v1/services/{namespace}/{name}/annotations"]["patch"].is_object(),
        "annotations endpoint must be present in OpenAPI schema"
    );

    let committed = include_str!("../openapi/openapi.json").replace("\r\n", "\n");
    assert_eq!(
        committed.trim_end(),
        generated.replace("\r\n", "\n").trim_end(),
        "openapi/openapi.json is out of sync; run `cargo run -- --export-openapi`"
    );
}
