pub mod health;

use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use tokio::sync::RwLock;
use tower_http::trace::TraceLayer;

use crate::api::health::{ReadinessState, healthz, readyz};
use crate::config::AppConfig;

/// Shared state passed to Axum handlers.
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub readiness: Arc<RwLock<ReadinessState>>,
}

impl AppState {
    /// Builds an [`AppState`] with the supplied config and initial readiness state.
    pub fn new(config: AppConfig, readiness: ReadinessState) -> Self {
        Self {
            config: Arc::new(config),
            readiness: Arc::new(RwLock::new(readiness)),
        }
    }
}

/// Builds the Axum HTTP router with probe endpoints and HTTP tracing middleware.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
