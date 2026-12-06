use std::collections::BTreeMap;
use std::sync::Arc;

use k8s_openapi::api::core::v1::Service;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{TailscaleConfig, is_valid_dns_1123_label};
use crate::domain::service::{
    GuardReason, ServiceSummary, ServiceSummaryList, classify_guardrail, summarize_service,
};
use crate::error::AppError;
use crate::k8s::repository::{ServiceMutation, ServiceRepository};

pub const TAILSCALE_HOSTNAME_ANNOTATION: &str = "tailscale.com/hostname";
pub const TAILSCALE_PROXY_GROUP_ANNOTATION: &str = "tailscale.com/proxy-group";
pub const TAILSCALE_PROXY_CLASS_ANNOTATION: &str = "tailscale.com/proxy-class";

/// Tri-state partial update for Tailscale Service annotations.
///
/// - `None`: leave the annotation untouched
/// - `Some(None)` / `Some(Some(""))`: remove the annotation
/// - `Some(Some(val))`: validate DNS-1123 and set the annotation
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnnotationPatch {
    pub hostname: Option<Option<String>>,
    pub proxy_group: Option<Option<String>>,
    pub proxy_class: Option<Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct SavedNodePort {
    port: i32,
    protocol: String,
    node_port: i32,
}

/// Orchestrates Service listing, single-Service inspection, and safe Tailscale toggling.
pub struct TailscaleServiceManager {
    repo: Arc<dyn ServiceRepository>,
    tailscale: TailscaleConfig,
}

impl TailscaleServiceManager {
    pub fn new(repo: Arc<dyn ServiceRepository>, tailscale: TailscaleConfig) -> Self {
        Self { repo, tailscale }
    }

    pub async fn list_service_summaries(&self) -> Result<ServiceSummaryList, AppError> {
        let list = self.repo.list_services().await?;
        let services: Vec<ServiceSummary> = list
            .services
            .iter()
            .map(|svc| summarize_service(svc, &self.tailscale))
            .collect();
        let total = services.len();

        Ok(ServiceSummaryList {
            discovery_scope: list.discovery_scope,
            namespaces: list.namespaces,
            warnings: list.warnings,
            total,
            services,
        })
    }

    pub async fn get_service_summary(
        &self,
        namespace: &str,
        name: &str,
    ) -> Result<ServiceSummary, AppError> {
        let svc = self.repo.get_service(namespace, name).await?;
        Ok(summarize_service(&svc, &self.tailscale))
    }

    /// Toggles Tailscale `LoadBalancer` exposure ON or OFF for a Service, retrying once
    /// on Kubernetes `resourceVersion` optimistic-concurrency conflicts.
    pub async fn set_tailscale_enabled(
        &self,
        namespace: &str,
        name: &str,
        enabled: bool,
    ) -> Result<ServiceSummary, AppError> {
        for attempt in 0..2 {
            let current = self.repo.get_service(namespace, name).await?;
            if let Some(reason) = classify_guardrail(&current, &self.tailscale) {
                return Err(guardrail_conflict(namespace, name, reason));
            }

            let summary = summarize_service(&current, &self.tailscale);
            if summary.tailscale_enabled == enabled {
                return Ok(summary);
            }

            let updated = if enabled {
                build_enable_service(current, &self.tailscale)?
            } else {
                build_disable_service(current, &self.tailscale)
            };

            match self
                .repo
                .mutate_service(
                    namespace,
                    name,
                    &ServiceMutation::Replace(Box::new(updated)),
                )
                .await
            {
                Ok(saved) => return Ok(summarize_service(&saved, &self.tailscale)),
                Err(AppError::Conflict { code, .. }) if code == "conflict" && attempt == 0 => {
                    continue;
                }
                Err(err) => return Err(err),
            }
        }

        Err(AppError::Conflict {
            code: "conflict".to_owned(),
            message: format!(
                "concurrent update conflict while mutating Service {namespace}/{name}"
            ),
            details: None,
        })
    }

    /// Updates `tailscale.com/hostname`, `tailscale.com/proxy-group`, and
    /// `tailscale.com/proxy-class` annotations on a toggleable Service.
    pub async fn update_tailscale_annotations(
        &self,
        namespace: &str,
        name: &str,
        patch: &AnnotationPatch,
    ) -> Result<ServiceSummary, AppError> {
        let normalized_hostname = normalize_annotation_value("hostname", patch.hostname.as_ref())?;
        let normalized_proxy_group =
            normalize_annotation_value("proxy_group", patch.proxy_group.as_ref())?;
        let normalized_proxy_class =
            normalize_annotation_value("proxy_class", patch.proxy_class.as_ref())?;

        for attempt in 0..2 {
            let mut current = self.repo.get_service(namespace, name).await?;
            if let Some(reason) = classify_guardrail(&current, &self.tailscale) {
                return Err(guardrail_conflict(namespace, name, reason));
            }

            let mut annotations = current.metadata.annotations.take().unwrap_or_default();
            let mut changed = false;

            changed |= apply_annotation_change(
                &mut annotations,
                TAILSCALE_HOSTNAME_ANNOTATION,
                &normalized_hostname,
            );
            changed |= apply_annotation_change(
                &mut annotations,
                TAILSCALE_PROXY_GROUP_ANNOTATION,
                &normalized_proxy_group,
            );
            changed |= apply_annotation_change(
                &mut annotations,
                TAILSCALE_PROXY_CLASS_ANNOTATION,
                &normalized_proxy_class,
            );

            current.metadata.annotations = (!annotations.is_empty()).then_some(annotations);

            if !changed {
                return Ok(summarize_service(&current, &self.tailscale));
            }

            match self
                .repo
                .mutate_service(
                    namespace,
                    name,
                    &ServiceMutation::Replace(Box::new(current)),
                )
                .await
            {
                Ok(saved) => return Ok(summarize_service(&saved, &self.tailscale)),
                Err(AppError::Conflict { code, .. }) if code == "conflict" && attempt == 0 => {
                    continue;
                }
                Err(err) => return Err(err),
            }
        }

        Err(AppError::Conflict {
            code: "conflict".to_owned(),
            message: format!(
                "concurrent update conflict while updating annotations on Service {namespace}/{name}"
            ),
            details: None,
        })
    }
}

fn normalize_annotation_value(
    field: &str,
    input: Option<&Option<String>>,
) -> Result<Option<Option<String>>, AppError> {
    match input {
        None => Ok(None),
        Some(None) => Ok(Some(None)),
        Some(Some(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(Some(None));
            }
            if !is_valid_dns_1123_label(trimmed) {
                return Err(AppError::Validation(format!(
                    "invalid {field} '{trimmed}': must be a valid Kubernetes DNS-1123 label"
                )));
            }
            Ok(Some(Some(trimmed.to_owned())))
        }
    }
}

fn apply_annotation_change(
    annotations: &mut BTreeMap<String, String>,
    key: &str,
    desired: &Option<Option<String>>,
) -> bool {
    match desired {
        None => false,
        Some(None) => annotations.remove(key).is_some(),
        Some(Some(value)) => {
            if annotations.get(key) == Some(value) {
                false
            } else {
                annotations.insert(key.to_owned(), value.clone());
                true
            }
        }
    }
}

fn guardrail_conflict(namespace: &str, name: &str, reason: GuardReason) -> AppError {
    AppError::Conflict {
        code: "guardrail_blocked".to_owned(),
        message: format!("Service {namespace}/{name} cannot be mutated by Tailscale panel"),
        details: Some(json!({ "guard_reason": reason })),
    }
}

fn build_enable_service(
    mut svc: Service,
    tailscale: &TailscaleConfig,
) -> Result<Service, AppError> {
    let spec = svc.spec.get_or_insert_with(Default::default);
    let current_type = spec.type_.clone().unwrap_or_else(|| "ClusterIP".to_owned());

    let mut annotations = svc.metadata.annotations.take().unwrap_or_default();
    annotations.insert(
        tailscale.previous_type_annotation.clone(),
        current_type.clone(),
    );

    if current_type == "NodePort" {
        let saved_ports: Vec<SavedNodePort> = spec
            .ports
            .as_ref()
            .map(|ports| {
                ports
                    .iter()
                    .filter_map(|p| {
                        p.node_port.map(|node_port| SavedNodePort {
                            port: p.port,
                            protocol: p.protocol.clone().unwrap_or_else(|| "TCP".to_owned()),
                            node_port,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        if !saved_ports.is_empty() {
            let encoded = serde_json::to_string(&saved_ports).map_err(|err| {
                AppError::Internal(format!("failed to serialize nodePort mappings: {err}"))
            })?;
            annotations.insert(tailscale.previous_node_ports_annotation.clone(), encoded);
        }
    }

    svc.metadata.annotations = Some(annotations);
    spec.type_ = Some("LoadBalancer".to_owned());
    spec.load_balancer_class = Some(tailscale.load_balancer_class.clone());
    Ok(svc)
}

fn build_disable_service(mut svc: Service, tailscale: &TailscaleConfig) -> Service {
    let mut annotations: BTreeMap<String, String> =
        svc.metadata.annotations.take().unwrap_or_default();

    let target_type = match annotations
        .remove(&tailscale.previous_type_annotation)
        .as_deref()
    {
        Some("NodePort") => "NodePort".to_owned(),
        _ => "ClusterIP".to_owned(),
    };

    let saved_node_ports: Vec<SavedNodePort> = annotations
        .remove(&tailscale.previous_node_ports_annotation)
        .and_then(|raw| serde_json::from_str::<Vec<SavedNodePort>>(&raw).ok())
        .unwrap_or_default();

    svc.metadata.annotations = (!annotations.is_empty()).then_some(annotations);

    let spec = svc.spec.get_or_insert_with(Default::default);
    spec.type_ = Some(target_type.clone());
    spec.load_balancer_class = None;

    if target_type == "ClusterIP" {
        if let Some(ports) = spec.ports.as_mut() {
            for p in ports {
                p.node_port = None;
            }
        }
        spec.health_check_node_port = None;
    } else if target_type == "NodePort"
        && !saved_node_ports.is_empty()
        && let Some(ports) = spec.ports.as_mut()
    {
        for p in ports {
            let proto = p.protocol.as_deref().unwrap_or("TCP");
            if let Some(saved) = saved_node_ports
                .iter()
                .find(|s| s.port == p.port && s.protocol.eq_ignore_ascii_case(proto))
            {
                p.node_port = Some(saved.node_port);
            }
        }
    }

    svc
}
