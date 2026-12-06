use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::Value;
use thiserror::Error;
use utoipa::ToSchema;

/// Structured JSON error envelope returned by HTTP handlers.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, ToSchema)]
pub struct ApiErrorResponse {
    pub error: ApiErrorBody,
}

/// Inner body of [`ApiErrorResponse`].
#[derive(Debug, Clone, Serialize, PartialEq, Eq, ToSchema)]
pub struct ApiErrorBody {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

/// Canonical application error type across config, Kubernetes, and HTTP layers.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("configuration error: {0}")]
    Config(String),

    #[error("validation error: {0}")]
    Validation(String),

    #[error("confirmation required: {0}")]
    ConfirmationRequired(String),

    #[error("forbidden: {0}")]
    Forbidden(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("{message}")]
    Conflict {
        code: String,
        message: String,
        details: Option<Value>,
    },

    #[error("kubernetes upstream error: {0}")]
    Upstream(String),

    #[error("not ready: {0}")]
    NotReady(String),

    #[error("internal error: {0}")]
    Internal(String),
}

impl AppError {
    /// Maps an [`AppError`] variant to its HTTP status code, machine code, and optional details.
    pub fn to_http_parts(&self) -> (StatusCode, ApiErrorBody) {
        match self {
            Self::Config(msg) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                ApiErrorBody {
                    code: "config_error".to_owned(),
                    message: msg.clone(),
                    details: None,
                },
            ),
            Self::Validation(msg) => (
                StatusCode::BAD_REQUEST,
                ApiErrorBody {
                    code: "invalid_identifier".to_owned(),
                    message: msg.clone(),
                    details: None,
                },
            ),
            Self::ConfirmationRequired(msg) => (
                StatusCode::BAD_REQUEST,
                ApiErrorBody {
                    code: "confirmation_required".to_owned(),
                    message: msg.clone(),
                    details: None,
                },
            ),
            Self::Forbidden(msg) => (
                StatusCode::FORBIDDEN,
                ApiErrorBody {
                    code: "forbidden".to_owned(),
                    message: msg.clone(),
                    details: None,
                },
            ),
            Self::NotFound(msg) => (
                StatusCode::NOT_FOUND,
                ApiErrorBody {
                    code: "not_found".to_owned(),
                    message: msg.clone(),
                    details: None,
                },
            ),
            Self::Conflict {
                code,
                message,
                details,
            } => (
                StatusCode::CONFLICT,
                ApiErrorBody {
                    code: code.clone(),
                    message: message.clone(),
                    details: details.clone(),
                },
            ),
            Self::Upstream(msg) => (
                StatusCode::BAD_GATEWAY,
                ApiErrorBody {
                    code: "kubernetes_upstream_error".to_owned(),
                    message: msg.clone(),
                    details: None,
                },
            ),
            Self::NotReady(msg) => (
                StatusCode::SERVICE_UNAVAILABLE,
                ApiErrorBody {
                    code: "not_ready".to_owned(),
                    message: msg.clone(),
                    details: None,
                },
            ),
            Self::Internal(msg) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                ApiErrorBody {
                    code: "internal_error".to_owned(),
                    message: msg.clone(),
                    details: None,
                },
            ),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, body) = self.to_http_parts();
        (status, Json(ApiErrorResponse { error: body })).into_response()
    }
}
