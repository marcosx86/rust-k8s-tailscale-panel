use std::collections::HashSet;

use k8s_openapi::api::core::v1::Service;
use serde::{Deserialize, Serialize};

use crate::config::TailscaleConfig;

/// Scope under which Kubernetes Services were discovered.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryScope {
    Cluster,
    Namespaced,
}

impl DiscoveryScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cluster => "cluster",
            Self::Namespaced => "namespaced",
        }
    }
}

/// Reason a Kubernetes Service is blocked from Tailscale LoadBalancer mutation.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GuardReason {
    KubernetesSystemService,
    UnsupportedServiceType,
    TailscaleManagedProxy,
    ForeignLoadBalancer,
}

/// Result of listing Services visible to the application under active RBAC.
#[derive(Debug, Clone)]
pub struct ServiceListResult {
    pub discovery_scope: DiscoveryScope,
    pub namespaces: Vec<String>,
    pub warnings: Vec<String>,
    pub services: Vec<Service>,
}

/// Classifies whether a Service is eligible for Tailscale LoadBalancer toggling.
pub fn classify_guardrail(svc: &Service, tailscale: &TailscaleConfig) -> Option<GuardReason> {
    let namespace = svc.metadata.namespace.as_deref().unwrap_or("");
    let name = svc.metadata.name.as_deref().unwrap_or("");

    if namespace == "default" && name == "kubernetes" {
        return Some(GuardReason::KubernetesSystemService);
    }

    let spec = svc.spec.as_ref();
    let svc_type = spec.and_then(|s| s.type_.as_deref()).unwrap_or("ClusterIP");

    if svc_type == "ExternalName" {
        return Some(GuardReason::UnsupportedServiceType);
    }

    let cluster_ip = spec.and_then(|s| s.cluster_ip.as_deref());
    let has_ports = spec
        .and_then(|s| s.ports.as_ref())
        .is_some_and(|ports| !ports.is_empty());

    if cluster_ip == Some("None") && !has_ports {
        return Some(GuardReason::UnsupportedServiceType);
    }

    let is_tailscale_proxy = svc
        .metadata
        .labels
        .as_ref()
        .and_then(|labels| labels.get("tailscale.com/managed"))
        .is_some_and(|val| val == "true");

    if is_tailscale_proxy {
        return Some(GuardReason::TailscaleManagedProxy);
    }

    if svc_type == "LoadBalancer" {
        let lb_class = spec.and_then(|s| s.load_balancer_class.as_deref());
        if lb_class != Some(tailscale.load_balancer_class.as_str()) {
            return Some(GuardReason::ForeignLoadBalancer);
        }
    }

    None
}

/// Excludes configured namespaces and sorts Services deterministically by `(namespace, name)`.
pub fn filter_and_sort_services(
    services: Vec<Service>,
    exclude_namespaces: &[String],
) -> Vec<Service> {
    let excluded: HashSet<&str> = exclude_namespaces.iter().map(String::as_str).collect();
    let mut filtered: Vec<Service> = services
        .into_iter()
        .filter(|svc| {
            let ns = svc.metadata.namespace.as_deref().unwrap_or("");
            !excluded.contains(ns)
        })
        .collect();

    filtered.sort_by(|a, b| {
        let a_ns = a
            .metadata
            .namespace
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase();
        let b_ns = b
            .metadata
            .namespace
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase();
        a_ns.cmp(&b_ns).then_with(|| {
            let a_name = a
                .metadata
                .name
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase();
            let b_name = b
                .metadata
                .name
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase();
            a_name.cmp(&b_name)
        })
    });

    filtered
}
