use axum::Json;
use axum::extract::{Path, Query, State};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::api::AppState;
use crate::api::services::validate_dns_1123;
use crate::domain::ingress::{IngressSummary, IngressSummaryList, TailscaleIngressManager};
use crate::error::AppError;

/// Optional RBAC-gated capabilities discovered at startup or runtime.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct Capabilities {
    pub ingress: bool,
    pub crds: bool,
}

/// Optional query parameters for `GET /api/v1/ingresses`.
#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct ListIngressesQuery {
    pub all: Option<bool>,
}

/// Payload for `PATCH /api/v1/ingresses/{namespace}/{name}/funnel`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
pub struct ToggleFunnelRequest {
    pub enabled: bool,
    #[serde(default)]
    pub confirm_public_exposure: bool,
}

fn require_ingress_manager(state: &AppState) -> Result<&TailscaleIngressManager, AppError> {
    state.ingress_manager.as_deref().ok_or_else(|| {
        AppError::NotReady("kubernetes Ingress manager is not initialized".to_owned())
    })
}

/// `GET /api/v1/capabilities`: Reports optional RBAC-gated feature availability.
#[utoipa::path(
    get,
    path = "/api/v1/capabilities",
    tag = "config",
    responses(
        (status = 200, description = "Discovered RBAC capabilities", body = Capabilities)
    )
)]
pub async fn get_capabilities(State(state): State<AppState>) -> Json<Capabilities> {
    Json(state.capabilities)
}

/// `GET /api/v1/ingresses`: Lists visible `networking.k8s.io/v1` Ingress resources.
#[utoipa::path(
    get,
    path = "/api/v1/ingresses",
    tag = "ingresses",
    params(ListIngressesQuery),
    responses(
        (status = 200, description = "Visible Kubernetes Ingresses", body = IngressSummaryList),
        (status = 403, description = "Kubernetes RBAC forbidden", body = crate::error::ApiErrorResponse),
        (status = 502, description = "Kubernetes upstream error", body = crate::error::ApiErrorResponse),
        (status = 503, description = "Ingress manager not ready", body = crate::error::ApiErrorResponse)
    )
)]
pub async fn list_ingresses(
    State(state): State<AppState>,
    Query(query): Query<ListIngressesQuery>,
) -> Result<Json<IngressSummaryList>, AppError> {
    let mgr = require_ingress_manager(&state)?;
    let list = mgr
        .list_ingress_summaries(query.all.unwrap_or(false))
        .await?;
    Ok(Json(list))
}

/// `GET /api/v1/ingresses/{namespace}/{name}`: Fetches a single Ingress summary.
#[utoipa::path(
    get,
    path = "/api/v1/ingresses/{namespace}/{name}",
    tag = "ingresses",
    params(
        ("namespace" = String, Path, description = "Kubernetes Ingress namespace (DNS-1123 label)"),
        ("name" = String, Path, description = "Kubernetes Ingress name (DNS-1123 label)")
    ),
    responses(
        (status = 200, description = "Single Ingress summary", body = IngressSummary),
        (status = 400, description = "Invalid DNS-1123 identifier", body = crate::error::ApiErrorResponse),
        (status = 403, description = "Kubernetes RBAC forbidden", body = crate::error::ApiErrorResponse),
        (status = 404, description = "Ingress not found", body = crate::error::ApiErrorResponse),
        (status = 502, description = "Kubernetes upstream error", body = crate::error::ApiErrorResponse)
    )
)]
pub async fn get_ingress(
    State(state): State<AppState>,
    Path((namespace, name)): Path<(String, String)>,
) -> Result<Json<IngressSummary>, AppError> {
    validate_dns_1123("namespace", &namespace)?;
    validate_dns_1123("name", &name)?;
    let mgr = require_ingress_manager(&state)?;
    let summary = mgr.get_ingress_summary(&namespace, &name).await?;
    Ok(Json(summary))
}

/// `PATCH /api/v1/ingresses/{namespace}/{name}/funnel`: Toggles Tailscale Funnel (`tailscale.com/funnel`).
#[utoipa::path(
    patch,
    path = "/api/v1/ingresses/{namespace}/{name}/funnel",
    tag = "ingresses",
    params(
        ("namespace" = String, Path, description = "Kubernetes Ingress namespace (DNS-1123 label)"),
        ("name" = String, Path, description = "Kubernetes Ingress name (DNS-1123 label)")
    ),
    request_body = ToggleFunnelRequest,
    responses(
        (status = 200, description = "Updated Ingress summary", body = IngressSummary),
        (status = 400, description = "Invalid DNS-1123 identifier or missing public exposure confirmation", body = crate::error::ApiErrorResponse),
        (status = 403, description = "Kubernetes RBAC forbidden", body = crate::error::ApiErrorResponse),
        (status = 404, description = "Ingress not found", body = crate::error::ApiErrorResponse),
        (status = 409, description = "Guardrail blocked or concurrent conflict", body = crate::error::ApiErrorResponse),
        (status = 502, description = "Kubernetes upstream error", body = crate::error::ApiErrorResponse)
    )
)]
pub async fn toggle_funnel(
    State(state): State<AppState>,
    Path((namespace, name)): Path<(String, String)>,
    Json(payload): Json<ToggleFunnelRequest>,
) -> Result<Json<IngressSummary>, AppError> {
    validate_dns_1123("namespace", &namespace)?;
    validate_dns_1123("name", &name)?;
    let mgr = require_ingress_manager(&state)?;
    let updated = mgr
        .set_funnel_enabled(
            &namespace,
            &name,
            payload.enabled,
            payload.confirm_public_exposure,
        )
        .await?;
    Ok(Json(updated))
}
