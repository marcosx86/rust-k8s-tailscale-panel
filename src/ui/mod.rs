use axum::http::header;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

const INDEX_HTML: &str = include_str!("../../assets/index.html");
const STYLES_CSS: &str = include_str!("../../assets/styles.css");
const APP_JS: &str = include_str!("../../assets/app.js");

const CSP_HEADER: &str = "default-src 'self'; style-src 'self'; script-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'";

fn asset_response(content_type: &'static str, body: &'static str) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY")),
            (
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            ),
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(CSP_HEADER),
            ),
        ],
        body,
    )
        .into_response()
}

/// `GET /`: Serves the embedded single-page dashboard HTML.
pub async fn index_html() -> Response {
    asset_response("text/html; charset=utf-8", INDEX_HTML)
}

/// `GET /assets/styles.css`: Serves the embedded CSS stylesheet.
pub async fn styles_css() -> Response {
    asset_response("text/css; charset=utf-8", STYLES_CSS)
}

/// `GET /assets/app.js`: Serves the embedded client JavaScript bundle.
pub async fn app_js() -> Response {
    asset_response("application/javascript; charset=utf-8", APP_JS)
}
