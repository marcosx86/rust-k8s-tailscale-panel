pub mod crds;
pub mod events;
pub mod health;
pub mod ingresses;
pub mod openapi;
pub mod services;

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, patch};
use tokio::sync::RwLock;
use tower_http::trace::TraceLayer;

use crate::api::crds::{list_connectors, list_proxy_classes, list_proxy_groups};
use crate::api::events::stream_events;
use crate::api::health::{ReadinessState, healthz, readyz};
use crate::api::ingresses::{
    Capabilities, get_capabilities, get_ingress, list_ingresses, toggle_funnel,
};
use crate::api::openapi::get_openapi_json;
use crate::api::services::{
    get_config, get_service, list_services, toggle_tailscale, update_tailscale_annotations,
};
use crate::config::AppConfig;
use crate::domain::ingress::TailscaleIngressManager;
use crate::domain::tailscale::TailscaleServiceManager;
use crate::k8s::crd_repository::TailscaleCrdRepository;
use crate::k8s::watcher::EventHub;
use crate::ui::{app_js, index_html, styles_css};

/// Shared state passed to Axum handlers.
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub readiness: Arc<RwLock<ReadinessState>>,
    pub manager: Option<Arc<TailscaleServiceManager>>,
    pub ingress_manager: Option<Arc<TailscaleIngressManager>>,
    pub crd_repo: Option<Arc<dyn TailscaleCrdRepository>>,
    pub event_hub: Option<Arc<EventHub>>,
    pub capabilities: Capabilities,
}

impl AppState {
    /// Builds an [`AppState`] without a [`TailscaleServiceManager`] (e.g. probe-only tests).
    pub fn new(config: AppConfig, readiness: ReadinessState) -> Self {
        Self {
            config: Arc::new(config),
            readiness: Arc::new(RwLock::new(readiness)),
            manager: None,
            ingress_manager: None,
            crd_repo: None,
            event_hub: None,
            capabilities: Capabilities::default(),
        }
    }

    /// Builds an [`AppState`] wired to a [`TailscaleServiceManager`].
    pub fn with_manager(
        config: AppConfig,
        readiness: ReadinessState,
        manager: Arc<TailscaleServiceManager>,
    ) -> Self {
        Self {
            config: Arc::new(config),
            readiness: Arc::new(RwLock::new(readiness)),
            manager: Some(manager),
            ingress_manager: None,
            crd_repo: None,
            event_hub: None,
            capabilities: Capabilities::default(),
        }
    }

    /// Attaches an [`EventHub`] for real-time SSE streaming (`/api/v1/events`).
    pub fn with_event_hub(mut self, hub: Arc<EventHub>) -> Self {
        self.event_hub = Some(hub);
        self
    }

    /// Attaches a [`TailscaleIngressManager`] for Layer 7 Ingress & Funnel endpoints.
    pub fn with_ingress_manager(mut self, manager: Arc<TailscaleIngressManager>) -> Self {
        self.ingress_manager = Some(manager);
        self
    }

    /// Attaches a [`TailscaleCrdRepository`] for `tailscale.com/v1alpha1` CRD discovery.
    pub fn with_crd_repo(mut self, repo: Arc<dyn TailscaleCrdRepository>) -> Self {
        self.crd_repo = Some(repo);
        self
    }

    /// Sets discovered optional RBAC capabilities.
    pub fn with_capabilities(mut self, capabilities: Capabilities) -> Self {
        self.capabilities = capabilities;
        self
    }
}

/// Builds the Axum HTTP router with probe, REST API, and OpenAPI endpoints.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index_html))
        .route("/assets/styles.css", get(styles_css))
        .route("/assets/app.js", get(app_js))
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/api/v1/config", get(get_config))
        .route("/api/v1/capabilities", get(get_capabilities))
        .route("/api/v1/events", get(stream_events))
        .route("/api/v1/services", get(list_services))
        .route("/api/v1/services/{namespace}/{name}", get(get_service))
        .route(
            "/api/v1/services/{namespace}/{name}/tailscale",
            patch(toggle_tailscale),
        )
        .route(
            "/api/v1/services/{namespace}/{name}/annotations",
            patch(update_tailscale_annotations),
        )
        .route("/api/v1/ingresses", get(list_ingresses))
        .route("/api/v1/ingresses/{namespace}/{name}", get(get_ingress))
        .route(
            "/api/v1/ingresses/{namespace}/{name}/funnel",
            patch(toggle_funnel),
        )
        .route("/api/v1/tailscale/proxy-groups", get(list_proxy_groups))
        .route("/api/v1/tailscale/proxy-classes", get(list_proxy_classes))
        .route("/api/v1/tailscale/connectors", get(list_connectors))
        .route("/api/v1/openapi.json", get(get_openapi_json))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
