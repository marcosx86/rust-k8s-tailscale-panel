use std::collections::HashSet;
use std::sync::Arc;

use futures::StreamExt;
use k8s_openapi::api::core::v1::Service;
use kube::Client;
use kube::api::Api;
use kube::runtime::watcher::{self, Event};
use serde::Serialize;
use tokio::sync::broadcast;
use tracing::{debug, warn};

use crate::config::{KubernetesConfig, TailscaleConfig};
use crate::domain::service::{DiscoveryScope, ServiceSummary, summarize_service};
use crate::k8s::client::resolve_fallback_namespaces;

const DEFAULT_HUB_CAPACITY: usize = 256;

/// Real-time event broadcast to connected SSE clients.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PanelEvent {
    ServiceUpsert(Box<ServiceSummary>),
    ServiceDelete { namespace: String, name: String },
    Resync,
}

/// Thread-safe broadcast hub for Kubernetes Service change events.
#[derive(Clone)]
pub struct EventHub {
    sender: broadcast::Sender<PanelEvent>,
}

impl Default for EventHub {
    fn default() -> Self {
        Self::new()
    }
}

impl EventHub {
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_HUB_CAPACITY)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(capacity);
        Self { sender }
    }

    pub fn publish(&self, event: PanelEvent) {
        let _ = self.sender.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PanelEvent> {
        self.sender.subscribe()
    }
}

/// Maps a Kubernetes `watcher::Event<Service>` into zero or more [`PanelEvent`]s,
/// suppressing Services inside `exclude_namespaces`.
pub fn map_watcher_event(
    event: Event<Service>,
    tailscale: &TailscaleConfig,
    exclude_namespaces: &[String],
) -> Vec<PanelEvent> {
    let excluded: HashSet<&str> = exclude_namespaces.iter().map(String::as_str).collect();

    match event {
        Event::Apply(svc) | Event::InitApply(svc) => {
            let ns = svc.metadata.namespace.as_deref().unwrap_or("");
            if excluded.contains(ns) {
                return Vec::new();
            }
            vec![PanelEvent::ServiceUpsert(Box::new(summarize_service(
                &svc, tailscale,
            )))]
        }
        Event::Delete(svc) => {
            let namespace = svc.metadata.namespace.unwrap_or_default();
            let name = svc.metadata.name.unwrap_or_default();
            if excluded.contains(namespace.as_str()) || namespace.is_empty() || name.is_empty() {
                return Vec::new();
            }
            vec![PanelEvent::ServiceDelete { namespace, name }]
        }
        Event::Init => Vec::new(),
        Event::InitDone => vec![PanelEvent::Resync],
    }
}

/// Spawns background `kube::runtime::watcher` tasks according to active [`DiscoveryScope`].
///
/// Failures inside the watch stream are logged as warnings and do not crash the process;
/// the UI retains HTTP polling as automatic fallback.
pub fn spawn_service_watchers(
    client: Client,
    scope: DiscoveryScope,
    k8s_config: KubernetesConfig,
    tailscale_config: TailscaleConfig,
    pod_ns_env: Option<String>,
    kubeconfig_default_ns: Option<String>,
    hub: Arc<EventHub>,
) {
    match scope {
        DiscoveryScope::Cluster => {
            let api: Api<Service> = Api::all(client);
            tokio::spawn(run_watch_loop(
                "cluster".to_owned(),
                api,
                tailscale_config,
                k8s_config.exclude_namespaces,
                hub,
            ));
        }
        DiscoveryScope::Namespaced => {
            let namespaces = resolve_fallback_namespaces(
                &k8s_config,
                pod_ns_env.as_deref(),
                kubeconfig_default_ns.as_deref(),
            );
            for ns in namespaces {
                let api: Api<Service> = Api::namespaced(client.clone(), &ns);
                tokio::spawn(run_watch_loop(
                    ns,
                    api,
                    tailscale_config.clone(),
                    k8s_config.exclude_namespaces.clone(),
                    hub.clone(),
                ));
            }
        }
    }
}

async fn run_watch_loop(
    scope_label: String,
    api: Api<Service>,
    tailscale: TailscaleConfig,
    exclude_namespaces: Vec<String>,
    hub: Arc<EventHub>,
) {
    let mut stream = Box::pin(watcher::watcher(api, watcher::Config::default()));
    debug!(scope = %scope_label, "started Kubernetes Service watcher");

    while let Some(item) = stream.next().await {
        match item {
            Ok(ev) => {
                for mapped in map_watcher_event(ev, &tailscale, &exclude_namespaces) {
                    hub.publish(mapped);
                }
            }
            Err(err) => {
                warn!(scope = %scope_label, error = %err, "Kubernetes Service watcher error; polling fallback active");
            }
        }
    }
}
