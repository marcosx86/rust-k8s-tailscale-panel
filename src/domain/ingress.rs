use std::collections::HashSet;
use std::sync::Arc;

use k8s_openapi::api::networking::v1::Ingress;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use crate::config::TailscaleConfig;
use crate::domain::service::{DiscoveryScope, GuardReason, SyncState};
use crate::error::AppError;
use crate::k8s::ingress_repository::{IngressMutation, IngressRepository};

pub const TAILSCALE_FUNNEL_ANNOTATION: &str = "tailscale.com/funnel";

/// Canonical summary of a Kubernetes `networking.k8s.io/v1` `Ingress`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct IngressSummary {
    pub namespace: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ingress_class_name: Option<String>,
    pub tailscale_managed: bool,
    pub funnel_enabled: bool,
    pub can_toggle_funnel: bool,
    pub tls_hosts: Vec<String>,
    pub external_urls: Vec<String>,
    pub sync_state: SyncState,
}

/// Collection of discovered Ingress summaries with RBAC scope metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct IngressSummaryList {
    pub discovery_scope: DiscoveryScope,
    pub namespaces: Vec<String>,
    pub warnings: Vec<String>,
    pub total: usize,
    pub ingresses: Vec<IngressSummary>,
}

/// Raw Kubernetes Ingress discovery result.
#[derive(Debug, Clone)]
pub struct IngressListResult {
    pub discovery_scope: DiscoveryScope,
    pub namespaces: Vec<String>,
    pub warnings: Vec<String>,
    pub ingresses: Vec<Ingress>,
}

/// Excludes configured namespaces and sorts Ingresses deterministically by `(namespace, name)`.
pub fn filter_and_sort_ingresses(
    ingresses: Vec<Ingress>,
    exclude_namespaces: &[String],
) -> Vec<Ingress> {
    let excluded: HashSet<&str> = exclude_namespaces.iter().map(String::as_str).collect();
    let mut filtered: Vec<Ingress> = ingresses
        .into_iter()
        .filter(|ing| {
            let ns = ing.metadata.namespace.as_deref().unwrap_or("");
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

/// Maps a Kubernetes `Ingress` into an [`IngressSummary`].
pub fn summarize_ingress(ing: &Ingress, tailscale: &TailscaleConfig) -> IngressSummary {
    let namespace = ing.metadata.namespace.clone().unwrap_or_default();
    let name = ing.metadata.name.clone().unwrap_or_default();
    let ingress_class_name = ing.spec.as_ref().and_then(|s| s.ingress_class_name.clone());

    let tailscale_managed =
        ingress_class_name.as_deref() == Some(tailscale.load_balancer_class.as_str());

    let funnel_enabled = ing
        .metadata
        .annotations
        .as_ref()
        .and_then(|anns| anns.get(TAILSCALE_FUNNEL_ANNOTATION))
        .is_some_and(|val| val.eq_ignore_ascii_case("true"));

    let mut tls_hosts = Vec::new();
    let mut seen_hosts = HashSet::new();
    if let Some(spec) = ing.spec.as_ref() {
        if let Some(tls_entries) = spec.tls.as_ref() {
            for tls in tls_entries {
                if let Some(hosts) = tls.hosts.as_ref() {
                    for host in hosts {
                        if !host.trim().is_empty() && seen_hosts.insert(host.clone()) {
                            tls_hosts.push(host.clone());
                        }
                    }
                }
            }
        }
        if let Some(rules) = spec.rules.as_ref() {
            for rule in rules {
                if let Some(host) = rule.host.as_ref()
                    && !host.trim().is_empty()
                    && seen_hosts.insert(host.clone())
                {
                    tls_hosts.push(host.clone());
                }
            }
        }
    }

    let mut external_urls = Vec::new();
    let mut seen_urls = HashSet::new();
    if let Some(entries) = ing
        .status
        .as_ref()
        .and_then(|st| st.load_balancer.as_ref())
        .and_then(|lb| lb.ingress.as_ref())
    {
        for entry in entries {
            let host = entry
                .hostname
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| entry.ip.as_deref().map(str::trim).filter(|s| !s.is_empty()));
            if let Some(host) = host {
                let url = format!("https://{host}");
                if seen_urls.insert(url.clone()) {
                    external_urls.push(url);
                }
            }
        }
    }

    let sync_state = if !tailscale_managed {
        SyncState::Disabled
    } else if external_urls.is_empty() {
        SyncState::Pending
    } else {
        SyncState::Ready
    };

    IngressSummary {
        namespace,
        name,
        ingress_class_name,
        tailscale_managed,
        funnel_enabled,
        can_toggle_funnel: tailscale_managed,
        tls_hosts,
        external_urls,
        sync_state,
    }
}

/// Orchestrates Layer 7 Ingress discovery and Tailscale Funnel toggling.
pub struct TailscaleIngressManager {
    repo: Arc<dyn IngressRepository>,
    tailscale: TailscaleConfig,
}

impl TailscaleIngressManager {
    pub fn new(repo: Arc<dyn IngressRepository>, tailscale: TailscaleConfig) -> Self {
        Self { repo, tailscale }
    }

    /// Probes whether the active RBAC grants Ingress listing; returns `false` on `403 Forbidden`.
    pub async fn check_capability(&self) -> bool {
        !matches!(
            self.repo.list_ingresses().await,
            Err(AppError::Forbidden(_))
        )
    }

    pub async fn list_ingress_summaries(
        &self,
        include_all: bool,
    ) -> Result<IngressSummaryList, AppError> {
        let list = self.repo.list_ingresses().await?;
        let ingresses: Vec<IngressSummary> = list
            .ingresses
            .iter()
            .map(|ing| summarize_ingress(ing, &self.tailscale))
            .filter(|summary| include_all || summary.tailscale_managed)
            .collect();
        let total = ingresses.len();

        Ok(IngressSummaryList {
            discovery_scope: list.discovery_scope,
            namespaces: list.namespaces,
            warnings: list.warnings,
            total,
            ingresses,
        })
    }

    pub async fn get_ingress_summary(
        &self,
        namespace: &str,
        name: &str,
    ) -> Result<IngressSummary, AppError> {
        let ing = self.repo.get_ingress(namespace, name).await?;
        Ok(summarize_ingress(&ing, &self.tailscale))
    }

    /// Toggles `tailscale.com/funnel` on a Tailscale-managed Ingress, requiring explicit
    /// `confirm_public_exposure == true` when enabling public internet access.
    pub async fn set_funnel_enabled(
        &self,
        namespace: &str,
        name: &str,
        enabled: bool,
        confirm_public_exposure: bool,
    ) -> Result<IngressSummary, AppError> {
        if enabled && !confirm_public_exposure {
            return Err(AppError::ConfirmationRequired(
                "enabling Tailscale Funnel exposes this Ingress to the public internet and requires confirm_public_exposure: true"
                    .to_owned(),
            ));
        }

        for attempt in 0..2 {
            let mut current = self.repo.get_ingress(namespace, name).await?;
            let summary = summarize_ingress(&current, &self.tailscale);

            if !summary.can_toggle_funnel {
                return Err(AppError::Conflict {
                    code: "guardrail_blocked".to_owned(),
                    message: format!(
                        "Ingress {namespace}/{name} is not managed by Tailscale ingress class '{}'",
                        self.tailscale.load_balancer_class
                    ),
                    details: Some(json!({ "guard_reason": GuardReason::UnsupportedServiceType })),
                });
            }

            if summary.funnel_enabled == enabled {
                return Ok(summary);
            }

            let mut annotations = current.metadata.annotations.take().unwrap_or_default();
            if enabled {
                annotations.insert(TAILSCALE_FUNNEL_ANNOTATION.to_owned(), "true".to_owned());
            } else {
                annotations.remove(TAILSCALE_FUNNEL_ANNOTATION);
            }
            current.metadata.annotations = (!annotations.is_empty()).then_some(annotations);

            match self
                .repo
                .mutate_ingress(
                    namespace,
                    name,
                    &IngressMutation::Replace(Box::new(current)),
                )
                .await
            {
                Ok(saved) => return Ok(summarize_ingress(&saved, &self.tailscale)),
                Err(AppError::Conflict { code, .. }) if code == "conflict" && attempt == 0 => {
                    continue;
                }
                Err(err) => return Err(err),
            }
        }

        Err(AppError::Conflict {
            code: "conflict".to_owned(),
            message: format!(
                "concurrent update conflict while mutating Ingress {namespace}/{name}"
            ),
            details: None,
        })
    }
}
