use axum::http::header;
use axum::response::{IntoResponse, Response};
use utoipa::OpenApi;

use crate::api::health::{HealthzResponse, ReadyzResponse};
use crate::api::ingresses::{Capabilities, ToggleFunnelRequest};
use crate::api::services::{
    PublicConfigResponse, ToggleTailscaleRequest, UpdateTailscaleAnnotationsRequest,
};
use crate::domain::crds::{
    ConnectorListResponse, ConnectorSummary, ProxyClassListResponse, ProxyClassSummary,
    ProxyGroupListResponse, ProxyGroupSummary,
};
use crate::domain::ingress::{IngressSummary, IngressSummaryList};
use crate::domain::service::{
    DiscoveryScope, ExternalUrl, GuardReason, HostKind, IngressEndpoint, ServicePortSummary,
    ServiceSummary, ServiceSummaryList, SyncState,
};
use crate::error::{ApiErrorBody, ApiErrorResponse, AppError};

/// OpenAPI 3.1 document for `rust-k8s-tailscale-panel`.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "rust-k8s-tailscale-panel API",
        version = "0.1.0",
        description = "Control panel API for discovering Kubernetes Services, toggling Tailscale LoadBalancer exposure, and polling tailscale-operator external URLs."
    ),
    paths(
        crate::api::health::healthz,
        crate::api::health::readyz,
        crate::api::services::get_config,
        crate::api::ingresses::get_capabilities,
        crate::api::services::list_services,
        crate::api::services::get_service,
        crate::api::services::toggle_tailscale,
        crate::api::services::update_tailscale_annotations,
        crate::api::ingresses::list_ingresses,
        crate::api::ingresses::get_ingress,
        crate::api::ingresses::toggle_funnel,
        crate::api::crds::list_proxy_groups,
        crate::api::crds::list_proxy_classes,
        crate::api::crds::list_connectors,
        crate::api::events::stream_events,
    ),
    components(
        schemas(
            HealthzResponse,
            ReadyzResponse,
            PublicConfigResponse,
            Capabilities,
            ToggleTailscaleRequest,
            UpdateTailscaleAnnotationsRequest,
            ToggleFunnelRequest,
            DiscoveryScope,
            GuardReason,
            SyncState,
            HostKind,
            ServicePortSummary,
            IngressEndpoint,
            ExternalUrl,
            ServiceSummary,
            ServiceSummaryList,
            IngressSummary,
            IngressSummaryList,
            ProxyGroupSummary,
            ProxyGroupListResponse,
            ProxyClassSummary,
            ProxyClassListResponse,
            ConnectorSummary,
            ConnectorListResponse,
            ApiErrorResponse,
            ApiErrorBody
        )
    ),
    tags(
        (name = "health", description = "Liveness and readiness probes"),
        (name = "config", description = "Public UI and Tailscale panel settings"),
        (name = "services", description = "Kubernetes Service discovery and inspection"),
        (name = "tailscale", description = "Tailscale LoadBalancer exposure mutations"),
        (name = "ingresses", description = "Layer 7 Tailscale Ingress and Funnel management"),
        (name = "crds", description = "Read-only Tailscale Operator CRD discovery"),
        (name = "events", description = "Real-time Kubernetes watch updates via SSE")
    )
)]
pub struct ApiDoc;

/// Serializes the OpenAPI 3.1 specification as pretty-printed JSON.
pub fn export_openapi_json() -> Result<String, AppError> {
    ApiDoc::openapi()
        .to_pretty_json()
        .map_err(|err| AppError::Internal(format!("failed to serialize OpenAPI JSON: {err}")))
}

/// `GET /api/v1/openapi.json`: Serves the live OpenAPI 3.1 JSON document.
pub async fn get_openapi_json() -> Result<Response, AppError> {
    let json = export_openapi_json()?;
    Ok(([(header::CONTENT_TYPE, "application/json")], json).into_response())
}
