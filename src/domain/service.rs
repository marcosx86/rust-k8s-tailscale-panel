use std::collections::{BTreeMap, HashSet};

use k8s_openapi::api::core::v1::Service;
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::config::TailscaleConfig;

/// Scope under which Kubernetes Services were discovered.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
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
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GuardReason {
    KubernetesSystemService,
    UnsupportedServiceType,
    TailscaleManagedProxy,
    ForeignLoadBalancer,
}

/// Synchronization status of Tailscale exposure with `tailscale-operator`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    Disabled,
    Pending,
    Ready,
    Conflict,
}

/// Type of host returned in `status.loadBalancer.ingress`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HostKind {
    Hostname,
    Ip,
}

/// Summary of an exposed Service port.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ServicePortSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub port: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_port: Option<String>,
    pub protocol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_port: Option<i32>,
}

/// LoadBalancer ingress address assigned by `tailscale-operator`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct IngressEndpoint {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
}

/// Synthesized external URL or socket endpoint derived from ingress + ports.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ExternalUrl {
    pub url: String,
    pub scheme: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<i32>,
    pub host_kind: HostKind,
    pub clickable: bool,
}

/// Canonical domain view of a Kubernetes `v1/Service`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ServiceSummary {
    pub namespace: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_version: Option<String>,
    pub service_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cluster_ip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_balancer_class: Option<String>,
    pub tailscale_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_type: Option<String>,
    pub can_toggle: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guard_reason: Option<GuardReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tailscale_hostname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_class: Option<String>,
    pub sync_state: SyncState,
    pub ports: Vec<ServicePortSummary>,
    pub ingress: Vec<IngressEndpoint>,
    pub external_urls: Vec<ExternalUrl>,
    pub annotations: BTreeMap<String, String>,
}

/// Paginated/filtered Service summary collection with discovery metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ServiceSummaryList {
    pub discovery_scope: DiscoveryScope,
    pub namespaces: Vec<String>,
    pub warnings: Vec<String>,
    pub total: usize,
    pub services: Vec<ServiceSummary>,
}

/// Result of listing raw Services visible to the application under active RBAC.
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

/// Maps a raw Kubernetes `v1/Service` into [`ServiceSummary`].
pub fn summarize_service(svc: &Service, tailscale: &TailscaleConfig) -> ServiceSummary {
    let namespace = svc.metadata.namespace.clone().unwrap_or_default();
    let name = svc.metadata.name.clone().unwrap_or_default();
    let uid = svc.metadata.uid.clone();
    let resource_version = svc.metadata.resource_version.clone();

    let spec = svc.spec.as_ref();
    let service_type = spec
        .and_then(|s| s.type_.clone())
        .unwrap_or_else(|| "ClusterIP".to_owned());
    let cluster_ip = spec.and_then(|s| s.cluster_ip.clone());
    let load_balancer_class = spec.and_then(|s| s.load_balancer_class.clone());

    let tailscale_enabled = service_type == "LoadBalancer"
        && load_balancer_class.as_deref() == Some(tailscale.load_balancer_class.as_str());

    let guard_reason = classify_guardrail(svc, tailscale);
    let can_toggle = guard_reason.is_none();

    let annotations: BTreeMap<String, String> = svc
        .metadata
        .annotations
        .as_ref()
        .map(|all| {
            all.iter()
                .filter(|(k, _)| {
                    k.starts_with("tailscale.com/")
                        || k.starts_with("tailscale-panel.io/")
                        || *k == &tailscale.previous_type_annotation
                        || *k == &tailscale.previous_node_ports_annotation
                })
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();

    let previous_type = annotations
        .get(&tailscale.previous_type_annotation)
        .cloned();
    let tailscale_hostname = annotations.get("tailscale.com/hostname").cloned();
    let proxy_group = annotations.get("tailscale.com/proxy-group").cloned();
    let proxy_class = annotations.get("tailscale.com/proxy-class").cloned();

    let ports: Vec<ServicePortSummary> = spec
        .and_then(|s| s.ports.as_ref())
        .map(|list| {
            list.iter()
                .map(|p| ServicePortSummary {
                    name: p.name.clone(),
                    port: p.port,
                    target_port: p.target_port.as_ref().map(format_int_or_string),
                    protocol: p.protocol.clone().unwrap_or_else(|| "TCP".to_owned()),
                    node_port: p.node_port,
                })
                .collect()
        })
        .unwrap_or_default();

    let ingress: Vec<IngressEndpoint> = svc
        .status
        .as_ref()
        .and_then(|st| st.load_balancer.as_ref())
        .and_then(|lb| lb.ingress.as_ref())
        .map(|entries| {
            entries
                .iter()
                .filter(|entry| entry.hostname.is_some() || entry.ip.is_some())
                .map(|entry| IngressEndpoint {
                    hostname: entry.hostname.clone(),
                    ip: entry.ip.clone(),
                })
                .collect()
        })
        .unwrap_or_default();

    let sync_state = if guard_reason == Some(GuardReason::ForeignLoadBalancer) {
        SyncState::Conflict
    } else if !tailscale_enabled {
        SyncState::Disabled
    } else if ingress.is_empty() {
        SyncState::Pending
    } else {
        SyncState::Ready
    };

    let external_urls = if tailscale_enabled {
        synthesize_external_urls(&ingress, &ports)
    } else {
        Vec::new()
    };

    ServiceSummary {
        namespace,
        name,
        uid,
        resource_version,
        service_type,
        cluster_ip,
        load_balancer_class,
        tailscale_enabled,
        previous_type,
        can_toggle,
        guard_reason,
        tailscale_hostname,
        proxy_group,
        proxy_class,
        sync_state,
        ports,
        ingress,
        external_urls,
        annotations,
    }
}

/// Derives deduplicated external URLs from ingress endpoints and Service ports.
pub fn synthesize_external_urls(
    ingress: &[IngressEndpoint],
    ports: &[ServicePortSummary],
) -> Vec<ExternalUrl> {
    let mut urls = Vec::new();
    let mut seen = HashSet::new();

    for endpoint in ingress {
        let (host, host_kind) = match (&endpoint.hostname, &endpoint.ip) {
            (Some(h), _) if !h.trim().is_empty() => (h.trim(), HostKind::Hostname),
            (_, Some(ip)) if !ip.trim().is_empty() => (ip.trim(), HostKind::Ip),
            _ => continue,
        };

        if ports.is_empty() {
            let url = format!("https://{host}");
            if seen.insert(url.clone()) {
                urls.push(ExternalUrl {
                    url,
                    scheme: "https".to_owned(),
                    port: None,
                    host_kind,
                    clickable: true,
                });
            }
            continue;
        }

        for p in ports {
            let proto = p.protocol.to_ascii_uppercase();
            if proto != "TCP" {
                let scheme = proto.to_ascii_lowercase();
                let url = format!("{host}:{}", p.port);
                if seen.insert(url.clone()) {
                    urls.push(ExternalUrl {
                        url,
                        scheme,
                        port: Some(p.port),
                        host_kind,
                        clickable: false,
                    });
                }
                continue;
            }

            let is_https = p.port == 443
                || p.port == 8443
                || p.name
                    .as_deref()
                    .map(|n| n.to_ascii_lowercase())
                    .is_some_and(|n| n.starts_with("https") || n == "tls");

            let scheme = if is_https { "https" } else { "http" };
            let url = if (scheme == "https" && p.port == 443) || (scheme == "http" && p.port == 80)
            {
                format!("{scheme}://{host}")
            } else {
                format!("{scheme}://{host}:{}", p.port)
            };

            if seen.insert(url.clone()) {
                urls.push(ExternalUrl {
                    url,
                    scheme: scheme.to_owned(),
                    port: Some(p.port),
                    host_kind,
                    clickable: true,
                });
            }
        }
    }

    urls
}

fn format_int_or_string(val: &IntOrString) -> String {
    match val {
        IntOrString::Int(n) => n.to_string(),
        IntOrString::String(s) => s.clone(),
    }
}
