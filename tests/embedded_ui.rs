use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use rust_k8s_tailscale_panel::{AppConfig, AppState, ReadinessState, build_router};
use tower::ServiceExt;

fn test_app() -> axum::Router {
    let state = AppState::new(
        AppConfig::default(),
        ReadinessState::Ready {
            discovery_scope: "cluster".to_owned(),
        },
    );
    build_router(state)
}

#[tokio::test]
async fn root_serves_valid_html_with_security_headers() {
    let app = test_app();
    let res = app
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/html; charset=utf-8"
    );
    assert_eq!(
        res.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    assert_eq!(res.headers().get(header::X_FRAME_OPTIONS).unwrap(), "DENY");
    assert_eq!(
        res.headers().get(header::REFERRER_POLICY).unwrap(),
        "no-referrer"
    );
    let csp = res
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(csp.contains("default-src 'self'"));
    assert!(!csp.contains("'unsafe-inline'"));

    let html =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(html.contains("<div id=\"app\""));
    assert!(html.contains("/assets/styles.css"));
    assert!(html.contains("/assets/app.js"));
    assert!(html.contains("id=\"deactivate-confirm-dialog\""));
    assert!(html.contains("id=\"deactivate-dialog-title\""));
    assert!(html.contains("id=\"deactivate-dialog-body\""));
    assert!(html.contains("id=\"deactivate-cancel-btn\""));
    assert!(html.contains("id=\"deactivate-confirm-btn\""));
    assert!(html.contains("aria-labelledby=\"deactivate-dialog-title\""));
    assert!(!html.contains("<script>"));
    assert!(!html.contains("<style>"));
}

#[tokio::test]
async fn static_css_and_js_assets_served_with_mime_types() {
    let app = test_app();

    let css_res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/assets/styles.css")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(css_res.status(), StatusCode::OK);
    assert_eq!(
        css_res.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/css; charset=utf-8"
    );
    let css = css_res.into_body().collect().await.unwrap().to_bytes();
    assert!(!css.is_empty());

    let js_res = app
        .oneshot(
            Request::builder()
                .uri("/assets/app.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(js_res.status(), StatusCode::OK);
    assert_eq!(
        js_res.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/javascript; charset=utf-8"
    );
    let js = String::from_utf8(
        js_res
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(js.contains("/api/v1/services"));
    assert!(js.contains("deactivate-confirm-dialog"));
    assert!(js.contains("Disable Tailscale LoadBalancer?"));
    assert!(js.contains("Disable Public Tailscale Funnel?"));
    assert!(!js.contains("innerHTML"));
}

#[tokio::test]
async fn unknown_asset_path_returns_404() {
    let app = test_app();
    let res = app
        .oneshot(
            Request::builder()
                .uri("/assets/missing.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}
