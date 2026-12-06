use axum::Json;
use axum::extract::{Path, Query, State};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::api::AppState;
use crate::api::ingresses::Capabilities;
use crate::config::is_valid_dns_1123_label;
use crate::domain::service::{ServiceSummary, ServiceSummaryList};
use crate::domain::tailscale::{AnnotationPatch, TailscaleServiceManager};
use crate::error::AppError;

/// Public panel configuration exposed to the Web UI and API consumers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct PublicConfigResponse {
    pub load_balancer_class: String,
    pub previous_type_annotation: String,
    pub poll_interval_ms: u64,
    pub poll_timeout_ms: u64,
    pub sse_enabled: bool,
    pub capabilities: Capabilities,
}

/// Optional query filters for `GET /api/v1/services`.
#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct ListServicesQuery {
    pub namespace: Option<String>,
    pub search: Option<String>,
    pub tailscale_only: Option<bool>,
}

/// Payload for `PATCH /api/v1/services/{namespace}/{name}/tailscale`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
pub struct ToggleTailscaleRequest {
    pub enabled: bool,
}

/// Payload for `PATCH /api/v1/services/{namespace}/{name}/annotations`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, ToSchema)]
pub struct UpdateTailscaleAnnotationsRequest {
    #[serde(default, deserialize_with = "deserialize_double_option")]
    #[schema(value_type = Option<String>, nullable = true)]
    pub hostname: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    #[schema(value_type = Option<String>, nullable = true)]
    pub proxy_group: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    #[schema(value_type = Option<String>, nullable = true)]
    pub proxy_class: Option<Option<String>>,
}

fn deserialize_double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<String>::deserialize(deserializer)?))
}

fn require_manager(state: &AppState) -> Result<&TailscaleServiceManager, AppError> {
    state.manager.as_deref().ok_or_else(|| {
        AppError::NotReady("kubernetes Service manager is not initialized".to_owned())
    })
}

pub(crate) fn validate_dns_1123(field: &str, value: &str) -> Result<(), AppError> {
    if !is_valid_dns_1123_label(value) {
        return Err(AppError::Validation(format!(
            "invalid {field} '{value}': must be a valid Kubernetes DNS-1123 label"
        )));
    }
    Ok(())
}

/// `GET /api/v1/config`: Returns public Tailscale & UI polling settings.
#[utoipa::path(
    get,
    path = "/api/v1/config",
    tag = "config",
    responses(
        (status = 200, description = "Public configuration", body = PublicConfigResponse)
    )
)]
pub async fn get_config(State(state): State<AppState>) -> Json<PublicConfigResponse> {
    Json(PublicConfigResponse {
        load_balancer_class: state.config.tailscale.load_balancer_class.clone(),
        previous_type_annotation: state.config.tailscale.previous_type_annotation.clone(),
        poll_interval_ms: state.config.ui.poll_interval_ms,
        poll_timeout_ms: state.config.ui.poll_timeout_ms,
        sse_enabled: state.config.ui.sse_enabled,
        capabilities: state.capabilities,
    })
}

/// `GET /api/v1/services`: Lists all visible Kubernetes Services with optional filters.
#[utoipa::path(
    get,
    path = "/api/v1/services",
    tag = "services",
    params(ListServicesQuery),
    responses(
        (status = 200, description = "Visible Kubernetes Services", body = ServiceSummaryList),
        (status = 403, description = "Kubernetes RBAC forbidden", body = crate::error::ApiErrorResponse),
        (status = 502, description = "Kubernetes upstream error", body = crate::error::ApiErrorResponse),
        (status = 503, description = "Kubernetes client not ready", body = crate::error::ApiErrorResponse)
    )
)]
pub async fn list_services(
    State(state): State<AppState>,
    Query(query): Query<ListServicesQuery>,
) -> Result<Json<ServiceSummaryList>, AppError> {
    let mgr = require_manager(&state)?;
    let mut list = mgr.list_service_summaries().await?;

    let ns_filter = query
        .namespace
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let search_filter = query
        .search
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let tailscale_only = query.tailscale_only.unwrap_or(false);

    list.services.retain(|svc| {
        if let Some(ns) = ns_filter
            && svc.namespace != ns
        {
            return false;
        }
        if tailscale_only && !svc.tailscale_enabled {
            return false;
        }
        if let Some(needle) = &search_filter {
            let matches_ns = svc.namespace.to_ascii_lowercase().contains(needle);
            let matches_name = svc.name.to_ascii_lowercase().contains(needle);
            let matches_url = svc
                .external_urls
                .iter()
                .any(|u| u.url.to_ascii_lowercase().contains(needle));
            if !matches_ns && !matches_name && !matches_url {
                return false;
            }
        }
        true
    });
    list.total = list.services.len();

    Ok(Json(list))
}

/// `GET /api/v1/services/{namespace}/{name}`: Fetches a single Service summary for status/URL polling.
#[utoipa::path(
    get,
    path = "/api/v1/services/{namespace}/{name}",
    tag = "services",
    params(
        ("namespace" = String, Path, description = "Kubernetes Service namespace (DNS-1123 label)"),
        ("name" = String, Path, description = "Kubernetes Service name (DNS-1123 label)")
    ),
    responses(
        (status = 200, description = "Single Service summary", body = ServiceSummary),
        (status = 400, description = "Invalid DNS-1123 identifier", body = crate::error::ApiErrorResponse),
        (status = 403, description = "Kubernetes RBAC forbidden", body = crate::error::ApiErrorResponse),
        (status = 404, description = "Service not found", body = crate::error::ApiErrorResponse),
        (status = 502, description = "Kubernetes upstream error", body = crate::error::ApiErrorResponse)
    )
)]
pub async fn get_service(
    State(state): State<AppState>,
    Path((namespace, name)): Path<(String, String)>,
) -> Result<Json<ServiceSummary>, AppError> {
    validate_dns_1123("namespace", &namespace)?;
    validate_dns_1123("name", &name)?;
    let mgr = require_manager(&state)?;
    let summary = mgr.get_service_summary(&namespace, &name).await?;
    Ok(Json(summary))
}

/// `PATCH /api/v1/services/{namespace}/{name}/tailscale`: Toggles Tailscale LoadBalancer exposure ON/OFF.
#[utoipa::path(
    patch,
    path = "/api/v1/services/{namespace}/{name}/tailscale",
    tag = "tailscale",
    params(
        ("namespace" = String, Path, description = "Kubernetes Service namespace (DNS-1123 label)"),
        ("name" = String, Path, description = "Kubernetes Service name (DNS-1123 label)")
    ),
    request_body = ToggleTailscaleRequest,
    responses(
        (status = 200, description = "Updated Service summary", body = ServiceSummary),
        (status = 400, description = "Invalid DNS-1123 identifier", body = crate::error::ApiErrorResponse),
        (status = 403, description = "Kubernetes RBAC forbidden", body = crate::error::ApiErrorResponse),
        (status = 404, description = "Service not found", body = crate::error::ApiErrorResponse),
        (status = 409, description = "Guardrail blocked or concurrent conflict", body = crate::error::ApiErrorResponse),
        (status = 502, description = "Kubernetes upstream error", body = crate::error::ApiErrorResponse)
    )
)]
pub async fn toggle_tailscale(
    State(state): State<AppState>,
    Path((namespace, name)): Path<(String, String)>,
    Json(payload): Json<ToggleTailscaleRequest>,
) -> Result<Json<ServiceSummary>, AppError> {
    validate_dns_1123("namespace", &namespace)?;
    validate_dns_1123("name", &name)?;
    let mgr = require_manager(&state)?;
    let updated = mgr
        .set_tailscale_enabled(&namespace, &name, payload.enabled)
        .await?;
    Ok(Json(updated))
}

/// `PATCH /api/v1/services/{namespace}/{name}/annotations`: Updates Tailscale hostname, ProxyGroup, and ProxyClass annotations.
#[utoipa::path(
    patch,
    path = "/api/v1/services/{namespace}/{name}/annotations",
    tag = "tailscale",
    params(
        ("namespace" = String, Path, description = "Kubernetes Service namespace (DNS-1123 label)"),
        ("name" = String, Path, description = "Kubernetes Service name (DNS-1123 label)")
    ),
    request_body = UpdateTailscaleAnnotationsRequest,
    responses(
        (status = 200, description = "Updated Service summary", body = ServiceSummary),
        (status = 400, description = "Invalid DNS-1123 identifier or annotation value", body = crate::error::ApiErrorResponse),
        (status = 403, description = "Kubernetes RBAC forbidden", body = crate::error::ApiErrorResponse),
        (status = 404, description = "Service not found", body = crate::error::ApiErrorResponse),
        (status = 409, description = "Guardrail blocked or concurrent conflict", body = crate::error::ApiErrorResponse),
        (status = 502, description = "Kubernetes upstream error", body = crate::error::ApiErrorResponse)
    )
)]
pub async fn update_tailscale_annotations(
    State(state): State<AppState>,
    Path((namespace, name)): Path<(String, String)>,
    Json(payload): Json<UpdateTailscaleAnnotationsRequest>,
) -> Result<Json<ServiceSummary>, AppError> {
    validate_dns_1123("namespace", &namespace)?;
    validate_dns_1123("name", &name)?;
    let mgr = require_manager(&state)?;
    let patch = AnnotationPatch {
        hostname: payload.hostname,
        proxy_group: payload.proxy_group,
        proxy_class: payload.proxy_class,
    };
    let updated = mgr
        .update_tailscale_annotations(&namespace, &name, &patch)
        .await?;
    Ok(Json(updated))
}
