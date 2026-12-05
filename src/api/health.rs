use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use utoipa::ToSchema;

use crate::api::AppState;

/// Readiness state tracked by the application for `/readyz`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadinessState {
    Ready { discovery_scope: String },
    NotReady { reason: String },
}

/// Response body for `GET /healthz`.
#[derive(Debug, Serialize, ToSchema)]
pub struct HealthzResponse {
    pub status: &'static str,
}

/// Response body for `GET /readyz`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(untagged)]
pub enum ReadyzResponse {
    Ready {
        status: &'static str,
        discovery_scope: String,
    },
    NotReady {
        status: &'static str,
        reason: String,
    },
}

/// `GET /healthz`: Liveness probe returning `200 OK` whenever the HTTP server is responsive.
#[utoipa::path(
    get,
    path = "/healthz",
    tag = "health",
    responses(
        (status = 200, description = "HTTP server is alive", body = HealthzResponse)
    )
)]
pub async fn healthz() -> impl IntoResponse {
    (StatusCode::OK, Json(HealthzResponse { status: "ok" }))
}

/// `GET /readyz`: Readiness probe returning `200 OK` when ready or `503 Service Unavailable`.
#[utoipa::path(
    get,
    path = "/readyz",
    tag = "health",
    responses(
        (status = 200, description = "Kubernetes client and Service discovery ready", body = ReadyzResponse),
        (status = 503, description = "Kubernetes client unavailable", body = ReadyzResponse)
    )
)]
pub async fn readyz(State(state): State<AppState>) -> Response {
    let guard = state.readiness.read().await;
    match &*guard {
        ReadinessState::Ready { discovery_scope } => (
            StatusCode::OK,
            Json(ReadyzResponse::Ready {
                status: "ready",
                discovery_scope: discovery_scope.clone(),
            }),
        )
            .into_response(),
        ReadinessState::NotReady { reason } => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ReadyzResponse::NotReady {
                status: "not_ready",
                reason: reason.clone(),
            }),
        )
            .into_response(),
    }
}
