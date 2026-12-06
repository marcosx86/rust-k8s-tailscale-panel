use std::collections::HashMap;
use std::fs;
use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use kube::api::{ApiResource, DynamicObject, GroupVersionKind};
use rust_k8s_tailscale_panel::api::ingresses::Capabilities;
use rust_k8s_tailscale_panel::k8s::crd_repository::{
    KubeCrdBackend, KubeTailscaleCrdRepository, TailscaleCrdRepository,
};
use rust_k8s_tailscale_panel::{AppConfig, AppError, AppState, ReadinessState, build_router};
use serde_json::{Value, json};
use serde_yaml::Value as YamlValue;
use tower::ServiceExt;

struct MockCrdBackend {
    resources: HashMap<String, Result<Vec<DynamicObject>, AppError>>,
}

impl MockCrdBackend {
    fn clone_err(err: &AppError) -> AppError {
        match err {
            AppError::Forbidden(m) => AppError::Forbidden(m.clone()),
            AppError::NotFound(m) => AppError::NotFound(m.clone()),
            AppError::Upstream(m) => AppError::Upstream(m.clone()),
            other => AppError::Internal(other.to_string()),
        }
    }
}

#[async_trait]
impl KubeCrdBackend for MockCrdBackend {
    async fn list_dynamic_cluster_resources(
        &self,
        _kind: &str,
        plural: &str,
    ) -> Result<Vec<DynamicObject>, AppError> {
        match self.resources.get(plural) {
            Some(Ok(items)) => Ok(items.clone()),
            Some(Err(err)) => Err(Self::clone_err(err)),
            None => Ok(Vec::new()),
        }
    }
}

fn dynamic_obj(kind: &str, plural: &str, name: &str, body: Value) -> DynamicObject {
    let gvk = GroupVersionKind::gvk("tailscale.com", "v1alpha1", kind);
    let ar = ApiResource::from_gvk_with_plural(&gvk, plural);
    let mut obj = DynamicObject::new(name, &ar);
    obj.data = body;
    obj
}

#[tokio::test]
async fn dynamic_crd_parsing_surfaces_proxy_groups_classes_and_connectors() {
    let mut resources = HashMap::new();
    resources.insert(
        "proxygroups".to_owned(),
        Ok(vec![dynamic_obj(
            "ProxyGroup",
            "proxygroups",
            "ingress-proxies",
            json!({
                "spec": { "type": "ingress", "replicas": 2 },
                "status": {
                    "devices": [{ "hostname": "ingress-proxies-0" }, { "hostname": "ingress-proxies-1" }],
                    "conditions": [{ "type": "ProxyGroupReady", "status": "True" }]
                }
            }),
        )]),
    );
    resources.insert(
        "proxyclasses".to_owned(),
        Ok(vec![dynamic_obj(
            "ProxyClass",
            "proxyclasses",
            "prod-proxies",
            json!({
                "spec": { "metrics": { "enable": true } },
                "status": {
                    "conditions": [{
                        "type": "ProxyClassReady",
                        "status": "True",
                        "message": "ProxyClass ready"
                    }]
                }
            }),
        )]),
    );
    resources.insert(
        "connectors".to_owned(),
        Ok(vec![dynamic_obj(
            "Connector",
            "connectors",
            "cluster-subnet-router",
            json!({
                "spec": {
                    "hostname": "k8s-subnet-router",
                    "subnetRouter": { "advertiseRoutes": ["10.244.0.0/16", "10.96.0.0/12"] },
                    "exitNode": true
                },
                "status": {
                    "tailnetIPs": ["100.64.5.12"],
                    "conditions": [{ "type": "ConnectorReady", "status": "True" }]
                }
            }),
        )]),
    );

    let repo: Arc<dyn TailscaleCrdRepository> =
        Arc::new(KubeTailscaleCrdRepository::new(MockCrdBackend {
            resources,
        }));
    assert!(repo.check_capability().await);

    let state = AppState::new(
        AppConfig::default(),
        ReadinessState::Ready {
            discovery_scope: "cluster".to_owned(),
        },
    )
    .with_crd_repo(repo)
    .with_capabilities(Capabilities {
        ingress: false,
        crds: true,
    });
    let app = build_router(state);

    let pg_res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/tailscale/proxy-groups")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pg_res.status(), StatusCode::OK);
    let pg: Value =
        serde_json::from_slice(&pg_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(pg["available"], true);
    assert_eq!(pg["items"][0]["name"], "ingress-proxies");
    assert_eq!(pg["items"][0]["group_type"], "ingress");
    assert_eq!(pg["items"][0]["replicas"], 2);
    assert_eq!(pg["items"][0]["ready_replicas"], 2);
    assert_eq!(pg["items"][0]["status_ready"], true);

    let pc_res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/tailscale/proxy-classes")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let pc: Value =
        serde_json::from_slice(&pc_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(pc["available"], true);
    assert_eq!(pc["items"][0]["name"], "prod-proxies");
    assert_eq!(pc["items"][0]["metrics_enabled"], true);
    assert_eq!(pc["items"][0]["ready"], true);

    let conn_res = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/tailscale/connectors")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let conn: Value =
        serde_json::from_slice(&conn_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(conn["available"], true);
    assert_eq!(conn["items"][0]["name"], "cluster-subnet-router");
    assert_eq!(conn["items"][0]["is_exit_node"], true);
    assert_eq!(conn["items"][0]["subnet_routes"][0], "10.244.0.0/16");
    assert_eq!(conn["items"][0]["tailnet_ips"][0], "100.64.5.12");
    assert_eq!(conn["items"][0]["ready"], true);
}

#[tokio::test]
async fn crd_discovery_degrades_gracefully_on_403_and_404() {
    let mut resources = HashMap::new();
    resources.insert(
        "proxygroups".to_owned(),
        Err(AppError::Forbidden("proxygroups forbidden".to_owned())),
    );
    resources.insert(
        "proxyclasses".to_owned(),
        Err(AppError::NotFound(
            "CRD proxyclasses not installed".to_owned(),
        )),
    );
    resources.insert(
        "connectors".to_owned(),
        Err(AppError::Forbidden("connectors forbidden".to_owned())),
    );

    let repo: Arc<dyn TailscaleCrdRepository> =
        Arc::new(KubeTailscaleCrdRepository::new(MockCrdBackend {
            resources,
        }));
    assert!(!repo.check_capability().await);

    let state = AppState::new(
        AppConfig::default(),
        ReadinessState::Ready {
            discovery_scope: "cluster".to_owned(),
        },
    )
    .with_crd_repo(repo);
    let app = build_router(state);

    for path in [
        "/api/v1/tailscale/proxy-groups",
        "/api/v1/tailscale/proxy-classes",
        "/api/v1/tailscale/connectors",
    ] {
        let res = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["available"], false);
        assert_eq!(body["items"].as_array().unwrap().len(), 0);
    }
}

#[test]
fn extended_crds_rbac_grants_read_only_tailscale_crd_verbs() {
    let raw = fs::read_to_string("deploy/kubernetes/rbac/extended-crds/clusterrole.yaml")
        .expect("read extended-crds clusterrole");
    let doc: YamlValue = serde_yaml::from_str(&raw).expect("parse yaml");
    let rules = doc["rules"].as_sequence().unwrap();
    assert_eq!(rules.len(), 2);

    let crd_rule = &rules[1];
    assert_eq!(
        crd_rule["apiGroups"].as_sequence().unwrap(),
        &[YamlValue::String("tailscale.com".to_owned())]
    );
    let resources: Vec<&str> = crd_rule["resources"]
        .as_sequence()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(resources, vec!["proxygroups", "proxyclasses", "connectors"]);

    let verbs: Vec<&str> = crd_rule["verbs"]
        .as_sequence()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(verbs, vec!["get", "list", "watch"]);
    assert!(!verbs.contains(&"patch"));
    assert!(!verbs.contains(&"update"));
    assert!(!verbs.contains(&"delete"));
}
