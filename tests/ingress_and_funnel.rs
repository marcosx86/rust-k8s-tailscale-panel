use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use k8s_openapi::api::networking::v1::{
    Ingress, IngressLoadBalancerIngress, IngressLoadBalancerStatus, IngressRule, IngressSpec,
    IngressStatus, IngressTLS,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use rust_k8s_tailscale_panel::api::ingresses::Capabilities;
use rust_k8s_tailscale_panel::config::{KubernetesConfig, TailscaleConfig};
use rust_k8s_tailscale_panel::domain::ingress::TailscaleIngressManager;
use rust_k8s_tailscale_panel::k8s::ingress_repository::{
    IngressMutation, KubeIngressBackend, KubeIngressRepository,
};
use rust_k8s_tailscale_panel::{AppConfig, AppError, AppState, ReadinessState, build_router};
use serde_json::{Value, json};
use serde_yaml::Value as YamlValue;
use tokio::sync::RwLock;
use tower::ServiceExt;

struct MockIngressBackend {
    ingresses: RwLock<HashMap<(String, String), Ingress>>,
    forbid_all: bool,
}

impl MockIngressBackend {
    fn new(initial: Vec<Ingress>, forbid_all: bool) -> Self {
        let mut map = HashMap::new();
        for ing in initial {
            let ns = ing.metadata.namespace.clone().unwrap_or_default();
            let name = ing.metadata.name.clone().unwrap_or_default();
            map.insert((ns, name), ing);
        }
        Self {
            ingresses: RwLock::new(map),
            forbid_all,
        }
    }
}

#[async_trait]
impl KubeIngressBackend for MockIngressBackend {
    async fn list_all_ingresses(&self) -> Result<Vec<Ingress>, AppError> {
        if self.forbid_all {
            return Err(AppError::Forbidden("ingresses forbidden".to_owned()));
        }
        Ok(self.ingresses.read().await.values().cloned().collect())
    }

    async fn list_namespaced_ingresses(&self, _namespace: &str) -> Result<Vec<Ingress>, AppError> {
        if self.forbid_all {
            return Err(AppError::Forbidden(
                "namespaced ingresses forbidden".to_owned(),
            ));
        }
        Ok(Vec::new())
    }

    async fn get_ingress(&self, namespace: &str, name: &str) -> Result<Ingress, AppError> {
        self.ingresses
            .read()
            .await
            .get(&(namespace.to_owned(), name.to_owned()))
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("ingress {namespace}/{name} not found")))
    }

    async fn mutate_ingress(
        &self,
        namespace: &str,
        name: &str,
        mutation: &IngressMutation,
    ) -> Result<Ingress, AppError> {
        let mut guard = self.ingresses.write().await;
        let key = (namespace.to_owned(), name.to_owned());
        if !guard.contains_key(&key) {
            return Err(AppError::NotFound(format!(
                "ingress {namespace}/{name} not found"
            )));
        }
        let updated = match mutation {
            IngressMutation::Replace(ing) => (**ing).clone(),
            IngressMutation::MergePatch(_) => {
                return Err(AppError::Internal("merge patch unsupported".to_owned()));
            }
        };
        guard.insert(key, updated.clone());
        Ok(updated)
    }
}

fn make_ingress(
    namespace: &str,
    name: &str,
    class_name: Option<&str>,
    hostname: Option<&str>,
    funnel: bool,
) -> Ingress {
    let mut annotations = BTreeMap::new();
    if funnel {
        annotations.insert("tailscale.com/funnel".to_owned(), "true".to_owned());
    }

    Ingress {
        metadata: ObjectMeta {
            namespace: Some(namespace.to_owned()),
            name: Some(name.to_owned()),
            annotations: (!annotations.is_empty()).then_some(annotations),
            resource_version: Some("1".to_owned()),
            ..Default::default()
        },
        spec: Some(IngressSpec {
            ingress_class_name: class_name.map(str::to_owned),
            tls: hostname.map(|h| {
                vec![IngressTLS {
                    hosts: Some(vec![h.to_owned()]),
                    ..Default::default()
                }]
            }),
            rules: hostname.map(|h| {
                vec![IngressRule {
                    host: Some(h.to_owned()),
                    ..Default::default()
                }]
            }),
            ..Default::default()
        }),
        status: hostname.map(|h| IngressStatus {
            load_balancer: Some(IngressLoadBalancerStatus {
                ingress: Some(vec![IngressLoadBalancerIngress {
                    hostname: Some(h.to_owned()),
                    ..Default::default()
                }]),
            }),
        }),
    }
}

fn build_ingress_test_app(initial: Vec<Ingress>) -> axum::Router {
    let repo = Arc::new(KubeIngressRepository::new(
        MockIngressBackend::new(initial, false),
        KubernetesConfig::default(),
        None,
        None,
    ));
    let mgr = Arc::new(TailscaleIngressManager::new(
        repo,
        TailscaleConfig::default(),
    ));
    let state = AppState::new(
        AppConfig::default(),
        ReadinessState::Ready {
            discovery_scope: "cluster".to_owned(),
        },
    )
    .with_ingress_manager(mgr)
    .with_capabilities(Capabilities {
        ingress: true,
        crds: false,
    });
    build_router(state)
}

#[tokio::test]
async fn forbidden_ingress_discovery_degrades_gracefully_without_failing_readyz() {
    let repo = Arc::new(KubeIngressRepository::new(
        MockIngressBackend::new(vec![], true),
        KubernetesConfig::default(),
        None,
        None,
    ));
    let mgr = Arc::new(TailscaleIngressManager::new(
        repo,
        TailscaleConfig::default(),
    ));

    let capable = mgr.check_capability().await;
    assert!(!capable);

    let state = AppState::new(
        AppConfig::default(),
        ReadinessState::Ready {
            discovery_scope: "cluster".to_owned(),
        },
    )
    .with_capabilities(Capabilities {
        ingress: capable,
        crds: false,
    });
    let app = build_router(state);

    let ready_res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/readyz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ready_res.status(), StatusCode::OK);

    let cap_res = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/capabilities")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cap_res.status(), StatusCode::OK);
    let caps: Value =
        serde_json::from_slice(&cap_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(caps["ingress"], false);
}

#[tokio::test]
async fn funnel_toggle_requires_public_exposure_confirmation() {
    let app = build_ingress_test_app(vec![make_ingress(
        "apps",
        "grafana",
        Some("tailscale"),
        Some("apps-grafana.tailnet-abc.ts.net"),
        false,
    )]);

    let res = app
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/v1/ingresses/apps/grafana/funnel")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "enabled": true,
                        "confirm_public_exposure": false
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let body: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["error"]["code"], "confirmation_required");
}

#[tokio::test]
async fn funnel_toggle_on_and_off_lifecycle() {
    let app = build_ingress_test_app(vec![
        make_ingress(
            "apps",
            "grafana",
            Some("tailscale"),
            Some("apps-grafana.tailnet-abc.ts.net"),
            false,
        ),
        make_ingress(
            "apps",
            "nginx-ing",
            Some("nginx"),
            Some("public.example.com"),
            false,
        ),
    ]);

    // Default listing filters to Tailscale-managed Ingresses only
    let list_res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/ingresses")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_res.status(), StatusCode::OK);
    let list_json: Value =
        serde_json::from_slice(&list_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(list_json["total"], 1);
    assert_eq!(list_json["ingresses"][0]["name"], "grafana");

    let on_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/v1/ingresses/apps/grafana/funnel")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "enabled": true,
                        "confirm_public_exposure": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(on_res.status(), StatusCode::OK);
    let on_json: Value =
        serde_json::from_slice(&on_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(on_json["funnel_enabled"], true);
    assert_eq!(
        on_json["external_urls"][0],
        "https://apps-grafana.tailnet-abc.ts.net"
    );

    let off_res = app
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/v1/ingresses/apps/grafana/funnel")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "enabled": false }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(off_res.status(), StatusCode::OK);
    let off_json: Value =
        serde_json::from_slice(&off_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(off_json["funnel_enabled"], false);
}

#[tokio::test]
async fn non_tailscale_ingress_funnel_toggle_blocked_with_409() {
    let app = build_ingress_test_app(vec![make_ingress(
        "apps",
        "nginx-ing",
        Some("nginx"),
        Some("public.example.com"),
        false,
    )]);

    let res = app
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/v1/ingresses/apps/nginx-ing/funnel")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "enabled": true,
                        "confirm_public_exposure": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::CONFLICT);
    let body: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["error"]["code"], "guardrail_blocked");
}

#[test]
fn extended_ingress_rbac_grants_only_services_and_ingresses() {
    let raw = fs::read_to_string("deploy/kubernetes/rbac/extended-ingress/clusterrole.yaml")
        .expect("read extended-ingress clusterrole");
    let doc: YamlValue = serde_yaml::from_str(&raw).expect("parse yaml");
    let rules = doc["rules"].as_sequence().unwrap();
    assert_eq!(rules.len(), 2);

    assert_eq!(
        rules[0]["resources"].as_sequence().unwrap(),
        &[YamlValue::String("services".to_owned())]
    );
    assert_eq!(
        rules[1]["apiGroups"].as_sequence().unwrap(),
        &[YamlValue::String("networking.k8s.io".to_owned())]
    );
    assert_eq!(
        rules[1]["resources"].as_sequence().unwrap(),
        &[YamlValue::String("ingresses".to_owned())]
    );
}
