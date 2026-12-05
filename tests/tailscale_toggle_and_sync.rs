use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use k8s_openapi::api::core::v1::{
    LoadBalancerIngress, LoadBalancerStatus, Service, ServicePort, ServiceSpec, ServiceStatus,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use rust_k8s_tailscale_panel::AppError;
use rust_k8s_tailscale_panel::config::TailscaleConfig;
use rust_k8s_tailscale_panel::domain::service::{
    DiscoveryScope, GuardReason, HostKind, ServiceListResult, SyncState, filter_and_sort_services,
};
use rust_k8s_tailscale_panel::domain::tailscale::TailscaleServiceManager;
use rust_k8s_tailscale_panel::k8s::repository::{ServiceMutation, ServiceRepository};
use tokio::sync::RwLock;

struct InMemoryServiceRepo {
    services: RwLock<HashMap<(String, String), Service>>,
    mutations: AtomicUsize,
}

impl InMemoryServiceRepo {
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

    async fn get_raw(&self, namespace: &str, name: &str) -> Service {
        self.services
            .read()
            .await
            .get(&(namespace.to_owned(), name.to_owned()))
            .cloned()
            .expect("service exists")
    }
}

#[async_trait]
impl ServiceRepository for InMemoryServiceRepo {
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
                return Err(AppError::Internal("merge patch unsupported in mock".into()));
            }
        };
        guard.insert(key, updated.clone());
        Ok(updated)
    }

    async fn check_readiness(&self) -> Result<DiscoveryScope, AppError> {
        Ok(DiscoveryScope::Cluster)
    }
}

fn port(port: i32, protocol: &str, name: Option<&str>, node_port: Option<i32>) -> ServicePort {
    ServicePort {
        name: name.map(str::to_owned),
        port,
        protocol: Some(protocol.to_owned()),
        node_port,
        ..Default::default()
    }
}

fn make_svc(
    namespace: &str,
    name: &str,
    svc_type: &str,
    lb_class: Option<&str>,
    ports: Vec<ServicePort>,
    ingress: Vec<LoadBalancerIngress>,
) -> Service {
    Service {
        metadata: ObjectMeta {
            namespace: Some(namespace.to_owned()),
            name: Some(name.to_owned()),
            resource_version: Some("1".to_owned()),
            ..Default::default()
        },
        spec: Some(ServiceSpec {
            type_: Some(svc_type.to_owned()),
            cluster_ip: Some("10.96.1.10".to_owned()),
            load_balancer_class: lb_class.map(str::to_owned),
            ports: (!ports.is_empty()).then_some(ports),
            ..Default::default()
        }),
        status: (!ingress.is_empty()).then_some(ServiceStatus {
            load_balancer: Some(LoadBalancerStatus {
                ingress: Some(ingress),
            }),
            ..Default::default()
        }),
    }
}

#[tokio::test]
async fn toggle_on_cluster_ip_to_tailscale_load_balancer() {
    let repo = Arc::new(InMemoryServiceRepo::new(vec![make_svc(
        "apps",
        "grafana",
        "ClusterIP",
        None,
        vec![port(80, "TCP", Some("http"), None)],
        vec![],
    )]));
    let mgr = TailscaleServiceManager::new(repo.clone(), TailscaleConfig::default());

    let summary = mgr
        .set_tailscale_enabled("apps", "grafana", true)
        .await
        .expect("enable tailscale");

    assert_eq!(summary.service_type, "LoadBalancer");
    assert_eq!(summary.load_balancer_class.as_deref(), Some("tailscale"));
    assert!(summary.tailscale_enabled);
    assert_eq!(summary.previous_type.as_deref(), Some("ClusterIP"));
    assert_eq!(summary.sync_state, SyncState::Pending);
}

#[tokio::test]
async fn toggle_on_node_port_preserves_explicit_node_ports() {
    let repo = Arc::new(InMemoryServiceRepo::new(vec![make_svc(
        "apps",
        "web",
        "NodePort",
        None,
        vec![port(80, "TCP", Some("http"), Some(30080))],
        vec![],
    )]));
    let mgr = TailscaleServiceManager::new(repo.clone(), TailscaleConfig::default());

    let summary = mgr
        .set_tailscale_enabled("apps", "web", true)
        .await
        .expect("enable from NodePort");

    assert_eq!(summary.previous_type.as_deref(), Some("NodePort"));
    let raw = repo.get_raw("apps", "web").await;
    let anns = raw.metadata.annotations.expect("annotations saved");
    assert_eq!(
        anns.get("tailscale-panel.io/previous-type")
            .map(String::as_str),
        Some("NodePort")
    );
    assert!(anns.contains_key("tailscale-panel.io/previous-node-ports"));
}

#[tokio::test]
async fn toggle_off_reverts_to_cluster_ip_and_clears_node_ports() {
    let mut svc = make_svc(
        "apps",
        "grafana",
        "LoadBalancer",
        Some("tailscale"),
        vec![port(80, "TCP", Some("http"), Some(31234))],
        vec![],
    );
    svc.spec.as_mut().unwrap().health_check_node_port = Some(31999);
    svc.metadata.annotations = Some(BTreeMap::from([(
        "tailscale-panel.io/previous-type".to_owned(),
        "ClusterIP".to_owned(),
    )]));

    let repo = Arc::new(InMemoryServiceRepo::new(vec![svc]));
    let mgr = TailscaleServiceManager::new(repo.clone(), TailscaleConfig::default());

    let summary = mgr
        .set_tailscale_enabled("apps", "grafana", false)
        .await
        .expect("disable tailscale");

    assert_eq!(summary.service_type, "ClusterIP");
    assert_eq!(summary.load_balancer_class, None);
    assert!(!summary.tailscale_enabled);
    assert_eq!(summary.previous_type, None);
    assert_eq!(summary.sync_state, SyncState::Disabled);
    assert_eq!(summary.ports[0].node_port, None);

    let raw = repo.get_raw("apps", "grafana").await;
    assert_eq!(raw.spec.unwrap().health_check_node_port, None);
    assert!(raw.metadata.annotations.is_none());
}

#[tokio::test]
async fn toggle_off_reverts_to_node_port_and_restores_explicit_node_ports() {
    let repo = Arc::new(InMemoryServiceRepo::new(vec![make_svc(
        "apps",
        "web",
        "NodePort",
        None,
        vec![port(80, "TCP", Some("http"), Some(30080))],
        vec![],
    )]));
    let mgr = TailscaleServiceManager::new(repo.clone(), TailscaleConfig::default());

    mgr.set_tailscale_enabled("apps", "web", true)
        .await
        .unwrap();
    let reverted = mgr
        .set_tailscale_enabled("apps", "web", false)
        .await
        .expect("revert to NodePort");

    assert_eq!(reverted.service_type, "NodePort");
    assert_eq!(reverted.load_balancer_class, None);
    assert_eq!(reverted.ports[0].node_port, Some(30080));
    assert!(
        !reverted
            .annotations
            .contains_key("tailscale-panel.io/previous-type")
    );
    assert!(
        !reverted
            .annotations
            .contains_key("tailscale-panel.io/previous-node-ports")
    );
}

#[tokio::test]
async fn toggle_off_without_annotation_defaults_to_cluster_ip() {
    let repo = Arc::new(InMemoryServiceRepo::new(vec![make_svc(
        "apps",
        "manual-ts",
        "LoadBalancer",
        Some("tailscale"),
        vec![port(443, "TCP", Some("https"), Some(32111))],
        vec![],
    )]));
    let mgr = TailscaleServiceManager::new(repo, TailscaleConfig::default());

    let reverted = mgr
        .set_tailscale_enabled("apps", "manual-ts", false)
        .await
        .expect("default revert to ClusterIP");

    assert_eq!(reverted.service_type, "ClusterIP");
    assert_eq!(reverted.load_balancer_class, None);
    assert_eq!(reverted.ports[0].node_port, None);
}

#[tokio::test]
async fn idempotent_toggles_avoid_unnecessary_writes() {
    let repo = Arc::new(InMemoryServiceRepo::new(vec![
        make_svc(
            "apps",
            "already-on",
            "LoadBalancer",
            Some("tailscale"),
            vec![port(80, "TCP", None, None)],
            vec![],
        ),
        make_svc(
            "apps",
            "already-off",
            "ClusterIP",
            None,
            vec![port(80, "TCP", None, None)],
            vec![],
        ),
    ]));
    let mgr = TailscaleServiceManager::new(repo.clone(), TailscaleConfig::default());

    mgr.set_tailscale_enabled("apps", "already-on", true)
        .await
        .unwrap();
    mgr.set_tailscale_enabled("apps", "already-off", false)
        .await
        .unwrap();

    assert_eq!(repo.mutation_count(), 0);
}

#[tokio::test]
async fn guardrail_blocks_mutation_with_conflict() {
    let repo = Arc::new(InMemoryServiceRepo::new(vec![
        make_svc(
            "default",
            "kubernetes",
            "ClusterIP",
            None,
            vec![port(443, "TCP", Some("https"), None)],
            vec![],
        ),
        make_svc(
            "apps",
            "metallb",
            "LoadBalancer",
            Some("metallb.io/l2"),
            vec![port(80, "TCP", None, None)],
            vec![],
        ),
    ]));
    let mgr = TailscaleServiceManager::new(repo.clone(), TailscaleConfig::default());

    let err_sys = mgr
        .set_tailscale_enabled("default", "kubernetes", true)
        .await
        .unwrap_err();
    assert!(matches!(
        err_sys,
        AppError::Conflict { ref code, .. } if code == "guardrail_blocked"
    ));

    let err_lb = mgr
        .set_tailscale_enabled("apps", "metallb", false)
        .await
        .unwrap_err();
    assert!(matches!(
        err_lb,
        AppError::Conflict { ref code, .. } if code == "guardrail_blocked"
    ));
    assert_eq!(repo.mutation_count(), 0);
}

#[tokio::test]
async fn external_url_synthesis_and_sync_states() {
    let svc_ready = make_svc(
        "apps",
        "multi",
        "LoadBalancer",
        Some("tailscale"),
        vec![
            port(80, "TCP", Some("http"), None),
            port(443, "TCP", Some("https"), None),
            port(8080, "TCP", Some("admin"), None),
            port(8443, "TCP", Some("metrics"), None),
            port(53, "UDP", Some("dns"), None),
        ],
        vec![LoadBalancerIngress {
            hostname: Some("apps-multi.tailnet-abc.ts.net".to_owned()),
            ip: Some("100.64.0.10".to_owned()),
            ..Default::default()
        }],
    );

    let svc_foreign = make_svc(
        "apps",
        "foreign",
        "LoadBalancer",
        Some("metallb.io/l2"),
        vec![port(80, "TCP", None, None)],
        vec![],
    );

    let repo = Arc::new(InMemoryServiceRepo::new(vec![svc_ready, svc_foreign]));
    let mgr = TailscaleServiceManager::new(repo, TailscaleConfig::default());

    let list = mgr.list_service_summaries().await.unwrap();
    let foreign = &list.services[0];
    assert_eq!(foreign.name, "foreign");
    assert_eq!(foreign.sync_state, SyncState::Conflict);
    assert_eq!(foreign.guard_reason, Some(GuardReason::ForeignLoadBalancer));

    let multi = &list.services[1];
    assert_eq!(multi.name, "multi");
    assert_eq!(multi.sync_state, SyncState::Ready);
    assert_eq!(multi.external_urls.len(), 5);
    assert_eq!(
        multi.external_urls[0].url,
        "http://apps-multi.tailnet-abc.ts.net"
    );
    assert_eq!(multi.external_urls[0].host_kind, HostKind::Hostname);
    assert!(multi.external_urls[0].clickable);

    assert_eq!(
        multi.external_urls[1].url,
        "https://apps-multi.tailnet-abc.ts.net"
    );
    assert_eq!(
        multi.external_urls[2].url,
        "http://apps-multi.tailnet-abc.ts.net:8080"
    );
    assert_eq!(
        multi.external_urls[3].url,
        "https://apps-multi.tailnet-abc.ts.net:8443"
    );
    assert_eq!(
        multi.external_urls[4].url,
        "apps-multi.tailnet-abc.ts.net:53"
    );
    assert_eq!(multi.external_urls[4].scheme, "udp");
    assert!(!multi.external_urls[4].clickable);
}
