use axum::Json;
use axum::extract::State;

use crate::api::AppState;
use crate::domain::crds::{ConnectorListResponse, ProxyClassListResponse, ProxyGroupListResponse};
use crate::error::AppError;
use crate::k8s::crd_repository::TailscaleCrdRepository;

fn require_crd_repo(state: &AppState) -> Result<&dyn TailscaleCrdRepository, AppError> {
    state.crd_repo.as_deref().ok_or_else(|| {
        AppError::NotReady("kubernetes CRD repository is not initialized".to_owned())
    })
}

/// `GET /api/v1/tailscale/proxy-groups`: Lists `ProxyGroup` CRDs or returns `available: false` on 403/404.
#[utoipa::path(
    get,
    path = "/api/v1/tailscale/proxy-groups",
    tag = "crds",
    responses(
        (status = 200, description = "ProxyGroup CRD discovery result", body = ProxyGroupListResponse),
        (status = 502, description = "Kubernetes upstream error", body = crate::error::ApiErrorResponse),
        (status = 503, description = "CRD repository not ready", body = crate::error::ApiErrorResponse)
    )
)]
pub async fn list_proxy_groups(
    State(state): State<AppState>,
) -> Result<Json<ProxyGroupListResponse>, AppError> {
    let repo = require_crd_repo(&state)?;
    let res = repo.list_proxy_groups().await?;
    Ok(Json(res))
}

/// `GET /api/v1/tailscale/proxy-classes`: Lists `ProxyClass` CRDs or returns `available: false` on 403/404.
#[utoipa::path(
    get,
    path = "/api/v1/tailscale/proxy-classes",
    tag = "crds",
    responses(
        (status = 200, description = "ProxyClass CRD discovery result", body = ProxyClassListResponse),
        (status = 502, description = "Kubernetes upstream error", body = crate::error::ApiErrorResponse),
        (status = 503, description = "CRD repository not ready", body = crate::error::ApiErrorResponse)
    )
)]
pub async fn list_proxy_classes(
    State(state): State<AppState>,
) -> Result<Json<ProxyClassListResponse>, AppError> {
    let repo = require_crd_repo(&state)?;
    let res = repo.list_proxy_classes().await?;
    Ok(Json(res))
}

/// `GET /api/v1/tailscale/connectors`: Lists `Connector` CRDs or returns `available: false` on 403/404.
#[utoipa::path(
    get,
    path = "/api/v1/tailscale/connectors",
    tag = "crds",
    responses(
        (status = 200, description = "Connector CRD discovery result", body = ConnectorListResponse),
        (status = 502, description = "Kubernetes upstream error", body = crate::error::ApiErrorResponse),
        (status = 503, description = "CRD repository not ready", body = crate::error::ApiErrorResponse)
    )
)]
pub async fn list_connectors(
    State(state): State<AppState>,
) -> Result<Json<ConnectorListResponse>, AppError> {
    let repo = require_crd_repo(&state)?;
    let res = repo.list_connectors().await?;
    Ok(Json(res))
}
