use std::collections::{BTreeMap, HashMap};
use std::io::Write;

use async_trait::async_trait;
use k8s_openapi::api::core::v1::{Service, ServicePort, ServiceSpec};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use rust_k8s_tailscale_panel::AppError;
use rust_k8s_tailscale_panel::config::{KubernetesConfig, TailscaleConfig};
use rust_k8s_tailscale_panel::domain::service::{DiscoveryScope, GuardReason, classify_guardrail};
use rust_k8s_tailscale_panel::k8s::repository::{
    KubeServiceBackend, KubeServiceRepository, ServiceMutation, ServiceRepository,
};
use tempfile::NamedTempFile;

struct MockKubeBackend {
    all_result: Result<Vec<Service>, AppError>,
    namespaced: HashMap<String, Result<Vec<Service>, AppError>>,
}

impl MockKubeBackend {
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
impl KubeServiceBackend for MockKubeBackend {
    async fn list_all_services(&self) -> Result<Vec<Service>, AppError> {
        match &self.all_result {
            Ok(list) => Ok(list.clone()),
            Err(err) => Err(Self::clone_err(err)),
        }
    }

    async fn list_namespaced_services(&self, namespace: &str) -> Result<Vec<Service>, AppError> {
        match self.namespaced.get(namespace) {
            Some(Ok(list)) => Ok(list.clone()),
            Some(Err(err)) => Err(Self::clone_err(err)),
            None => Ok(Vec::new()),
        }
    }

    async fn get_service(&self, _namespace: &str, _name: &str) -> Result<Service, AppError> {
        Err(AppError::NotFound("not implemented in mock".to_owned()))
    }

    async fn mutate_service(
        &self,
        _namespace: &str,
        _name: &str,
        _mutation: &ServiceMutation,
    ) -> Result<Service, AppError> {
        Err(AppError::Internal("not implemented in mock".to_owned()))
    }
}

fn make_service(
    namespace: &str,
    name: &str,
    svc_type: &str,
    cluster_ip: Option<&str>,
    lb_class: Option<&str>,
    ports: Vec<i32>,
    labels: BTreeMap<String, String>,
) -> Service {
    let service_ports = if ports.is_empty() {
        None
    } else {
        Some(
            ports
                .into_iter()
                .map(|port| ServicePort {
                    port,
                    ..Default::default()
                })
                .collect(),
        )
    };

    Service {
        metadata: ObjectMeta {
            namespace: Some(namespace.to_owned()),
            name: Some(name.to_owned()),
            labels: (!labels.is_empty()).then_some(labels),
            ..Default::default()
        },
        spec: Some(ServiceSpec {
            type_: Some(svc_type.to_owned()),
            cluster_ip: cluster_ip.map(str::to_owned),
            load_balancer_class: lb_class.map(str::to_owned),
            ports: service_ports,
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tokio::test]
async fn cluster_wide_discovery_success_and_deterministic_sort() {
    let backend = MockKubeBackend {
        all_result: Ok(vec![
            make_service(
                "monitoring",
                "prometheus",
                "ClusterIP",
                Some("10.0.0.2"),
                None,
                vec![9090],
                BTreeMap::new(),
            ),
            make_service(
                "apps",
                "zeta",
                "ClusterIP",
                Some("10.0.0.3"),
                None,
                vec![80],
                BTreeMap::new(),
            ),
            make_service(
                "apps",
                "alpha",
                "ClusterIP",
                Some("10.0.0.4"),
                None,
                vec![80],
                BTreeMap::new(),
            ),
            make_service(
                "default",
                "kubernetes",
                "ClusterIP",
                Some("10.0.0.1"),
                None,
                vec![443],
                BTreeMap::new(),
            ),
        ]),
        namespaced: HashMap::new(),
    };

    let repo = KubeServiceRepository::new(backend, KubernetesConfig::default(), None, None);
    let result = repo.list_services().await.expect("cluster discovery");

    assert_eq!(result.discovery_scope, DiscoveryScope::Cluster);
    assert!(result.namespaces.is_empty());
    assert!(result.warnings.is_empty());

    let pairs: Vec<(&str, &str)> = result
        .services
        .iter()
        .map(|s| {
            (
                s.metadata.namespace.as_deref().unwrap(),
                s.metadata.name.as_deref().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("apps", "alpha"),
            ("apps", "zeta"),
            ("default", "kubernetes"),
            ("monitoring", "prometheus"),
        ]
    );
}

#[tokio::test]
async fn forbidden_fallback_to_configured_namespaces() {
    let mut namespaced = HashMap::new();
    namespaced.insert(
        "team-a".to_owned(),
        Ok(vec![make_service(
            "team-a",
            "api",
            "ClusterIP",
            Some("10.0.1.1"),
            None,
            vec![8080],
            BTreeMap::new(),
        )]),
    );
    namespaced.insert(
        "team-b".to_owned(),
        Ok(vec![make_service(
            "team-b",
            "web",
            "ClusterIP",
            Some("10.0.1.2"),
            None,
            vec![80],
            BTreeMap::new(),
        )]),
    );

    let backend = MockKubeBackend {
        all_result: Err(AppError::Forbidden("cluster services forbidden".to_owned())),
        namespaced,
    };

    let cfg = KubernetesConfig {
        namespaces: vec!["team-b".to_owned(), "team-a".to_owned()],
        ..Default::default()
    };

    let repo = KubeServiceRepository::new(backend, cfg, None, None);
    let result = repo.list_services().await.expect("fallback discovery");

    assert_eq!(result.discovery_scope, DiscoveryScope::Namespaced);
    assert_eq!(result.namespaces, vec!["team-b", "team-a"]);
    assert!(result.warnings.is_empty());
    assert_eq!(result.services.len(), 2);
    assert_eq!(
        result.services[0].metadata.namespace.as_deref(),
        Some("team-a")
    );
    assert_eq!(
        result.services[1].metadata.namespace.as_deref(),
        Some("team-b")
    );
}

#[tokio::test]
async fn forbidden_fallback_to_pod_namespace_file() {
    let mut ns_file = NamedTempFile::new().expect("temp pod namespace file");
    writeln!(ns_file, "staging").expect("write pod namespace");

    let mut namespaced = HashMap::new();
    namespaced.insert(
        "staging".to_owned(),
        Ok(vec![make_service(
            "staging",
            "grafana",
            "ClusterIP",
            Some("10.0.2.1"),
            None,
            vec![3000],
            BTreeMap::new(),
        )]),
    );

    let backend = MockKubeBackend {
        all_result: Err(AppError::Forbidden("forbidden".to_owned())),
        namespaced,
    };

    let cfg = KubernetesConfig {
        pod_namespace_path: ns_file.path().to_path_buf(),
        ..Default::default()
    };

    let repo = KubeServiceRepository::new(backend, cfg, Some("fallback-env".to_owned()), None);
    let result = repo.list_services().await.expect("pod ns file fallback");

    assert_eq!(result.discovery_scope, DiscoveryScope::Namespaced);
    assert_eq!(result.namespaces, vec!["staging"]);
    assert_eq!(result.services.len(), 1);
    assert_eq!(result.services[0].metadata.name.as_deref(), Some("grafana"));
}

#[tokio::test]
async fn partial_forbidden_across_namespaces_records_warning() {
    let mut namespaced = HashMap::new();
    namespaced.insert(
        "team-a".to_owned(),
        Ok(vec![make_service(
            "team-a",
            "svc-a",
            "ClusterIP",
            Some("10.0.3.1"),
            None,
            vec![80],
            BTreeMap::new(),
        )]),
    );
    namespaced.insert(
        "team-b".to_owned(),
        Err(AppError::Forbidden("cannot list team-b".to_owned())),
    );

    let backend = MockKubeBackend {
        all_result: Err(AppError::Forbidden("cluster forbidden".to_owned())),
        namespaced,
    };

    let cfg = KubernetesConfig {
        namespaces: vec!["team-a".to_owned(), "team-b".to_owned()],
        ..Default::default()
    };

    let repo = KubeServiceRepository::new(backend, cfg, None, None);
    let result = repo
        .list_services()
        .await
        .expect("partial fallback succeeds");

    assert_eq!(result.discovery_scope, DiscoveryScope::Namespaced);
    assert_eq!(result.services.len(), 1);
    assert_eq!(result.warnings.len(), 1);
    assert!(result.warnings[0].contains("team-b"));
}

#[tokio::test]
async fn all_namespaces_forbidden_returns_error() {
    let mut namespaced = HashMap::new();
    namespaced.insert(
        "team-a".to_owned(),
        Err(AppError::Forbidden("denied".to_owned())),
    );

    let backend = MockKubeBackend {
        all_result: Err(AppError::Forbidden("cluster denied".to_owned())),
        namespaced,
    };

    let cfg = KubernetesConfig {
        namespaces: vec!["team-a".to_owned()],
        ..Default::default()
    };

    let repo = KubeServiceRepository::new(backend, cfg, None, None);
    let err = repo.list_services().await.unwrap_err();
    assert!(matches!(err, AppError::Forbidden(_)));
}

#[tokio::test]
async fn exclude_namespaces_filtered_in_cluster_and_namespaced_modes() {
    let backend_cluster = MockKubeBackend {
        all_result: Ok(vec![
            make_service(
                "kube-system",
                "coredns",
                "ClusterIP",
                Some("10.0.0.10"),
                None,
                vec![53],
                BTreeMap::new(),
            ),
            make_service(
                "apps",
                "web",
                "ClusterIP",
                Some("10.0.0.11"),
                None,
                vec![80],
                BTreeMap::new(),
            ),
        ]),
        namespaced: HashMap::new(),
    };
    let cfg_cluster = KubernetesConfig {
        exclude_namespaces: vec!["kube-system".to_owned()],
        ..Default::default()
    };
    let repo_cluster = KubeServiceRepository::new(backend_cluster, cfg_cluster, None, None);
    let res_cluster = repo_cluster.list_services().await.unwrap();
    assert_eq!(res_cluster.services.len(), 1);
    assert_eq!(
        res_cluster.services[0].metadata.namespace.as_deref(),
        Some("apps")
    );

    let mut namespaced = HashMap::new();
    namespaced.insert(
        "apps".to_owned(),
        Ok(vec![make_service(
            "apps",
            "web",
            "ClusterIP",
            Some("10.0.0.11"),
            None,
            vec![80],
            BTreeMap::new(),
        )]),
    );
    let backend_ns = MockKubeBackend {
        all_result: Err(AppError::Forbidden("denied".to_owned())),
        namespaced,
    };
    let cfg_ns = KubernetesConfig {
        namespaces: vec!["kube-system".to_owned(), "apps".to_owned()],
        exclude_namespaces: vec!["kube-system".to_owned()],
        ..Default::default()
    };
    let repo_ns = KubeServiceRepository::new(backend_ns, cfg_ns, None, None);
    let res_ns = repo_ns.list_services().await.unwrap();
    assert_eq!(res_ns.namespaces, vec!["apps"]);
    assert_eq!(res_ns.services.len(), 1);
}

#[test]
fn guardrail_classification_matrix() {
    let ts_cfg = TailscaleConfig::default();

    let k8s_sys = make_service(
        "default",
        "kubernetes",
        "ClusterIP",
        Some("10.96.0.1"),
        None,
        vec![443],
        BTreeMap::new(),
    );
    assert_eq!(
        classify_guardrail(&k8s_sys, &ts_cfg),
        Some(GuardReason::KubernetesSystemService)
    );

    let ext_name = make_service(
        "apps",
        "ext",
        "ExternalName",
        None,
        None,
        vec![80],
        BTreeMap::new(),
    );
    assert_eq!(
        classify_guardrail(&ext_name, &ts_cfg),
        Some(GuardReason::UnsupportedServiceType)
    );

    let portless_headless = make_service(
        "apps",
        "headless",
        "ClusterIP",
        Some("None"),
        None,
        vec![],
        BTreeMap::new(),
    );
    assert_eq!(
        classify_guardrail(&portless_headless, &ts_cfg),
        Some(GuardReason::UnsupportedServiceType)
    );

    let headless_with_port = make_service(
        "apps",
        "headless-http",
        "ClusterIP",
        Some("None"),
        None,
        vec![80],
        BTreeMap::new(),
    );
    assert_eq!(classify_guardrail(&headless_with_port, &ts_cfg), None);

    let mut proxy_labels = BTreeMap::new();
    proxy_labels.insert("tailscale.com/managed".to_owned(), "true".to_owned());
    let ts_proxy = make_service(
        "tailscale",
        "ts-proxy",
        "ClusterIP",
        Some("10.96.5.5"),
        None,
        vec![80],
        proxy_labels,
    );
    assert_eq!(
        classify_guardrail(&ts_proxy, &ts_cfg),
        Some(GuardReason::TailscaleManagedProxy)
    );

    let foreign_lb = make_service(
        "apps",
        "ingress-nginx",
        "LoadBalancer",
        Some("10.96.8.1"),
        Some("metallb.io/l2"),
        vec![443],
        BTreeMap::new(),
    );
    assert_eq!(
        classify_guardrail(&foreign_lb, &ts_cfg),
        Some(GuardReason::ForeignLoadBalancer)
    );

    let default_lb = make_service(
        "apps",
        "aws-nlb",
        "LoadBalancer",
        Some("10.96.8.2"),
        None,
        vec![443],
        BTreeMap::new(),
    );
    assert_eq!(
        classify_guardrail(&default_lb, &ts_cfg),
        Some(GuardReason::ForeignLoadBalancer)
    );

    let ts_lb = make_service(
        "apps",
        "grafana",
        "LoadBalancer",
        Some("10.96.8.3"),
        Some("tailscale"),
        vec![80],
        BTreeMap::new(),
    );
    assert_eq!(classify_guardrail(&ts_lb, &ts_cfg), None);

    let cluster_ip = make_service(
        "apps",
        "whoami",
        "ClusterIP",
        Some("10.96.8.4"),
        None,
        vec![80],
        BTreeMap::new(),
    );
    assert_eq!(classify_guardrail(&cluster_ip, &ts_cfg), None);

    let node_port = make_service(
        "apps",
        "api",
        "NodePort",
        Some("10.96.8.5"),
        None,
        vec![8080],
        BTreeMap::new(),
    );
    assert_eq!(classify_guardrail(&node_port, &ts_cfg), None);
}
