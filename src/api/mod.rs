pub mod events;
pub mod health;
pub mod openapi;
pub mod services;

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, patch};
use tokio::sync::RwLock;
use tower_http::trace::TraceLayer;

use crate::api::events::stream_events;
use crate::api::health::{ReadinessState, healthz, readyz};
use crate::api::openapi::get_openapi_json;
use crate::api::services::{
    get_config, get_service, list_services, toggle_tailscale, update_tailscale_annotations,
};
use crate::config::AppConfig;
use crate::domain::tailscale::TailscaleServiceManager;
use crate::k8s::watcher::EventHub;
use crate::ui::{app_js, index_html, styles_css};

/// Shared state passed to Axum handlers.
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub readiness: Arc<RwLock<ReadinessState>>,
    pub manager: Option<Arc<TailscaleServiceManager>>,
    pub event_hub: Option<Arc<EventHub>>,
}

impl AppState {
    /// Builds an [`AppState`] without a [`TailscaleServiceManager`] (e.g. probe-only tests).
    pub fn new(config: AppConfig, readiness: ReadinessState) -> Self {
        Self {
            config: Arc::new(config),
            readiness: Arc::new(RwLock::new(readiness)),
            manager: None,
            event_hub: None,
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
            event_hub: None,
        }
    }

    /// Attaches an [`EventHub`] for real-time SSE streaming (`/api/v1/events`).
    pub fn with_event_hub(mut self, hub: Arc<EventHub>) -> Self {
        self.event_hub = Some(hub);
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
        .route("/api/v1/openapi.json", get(get_openapi_json))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
