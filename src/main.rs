use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use rust_k8s_tailscale_panel::api::openapi::export_openapi_json;
use rust_k8s_tailscale_panel::domain::tailscale::TailscaleServiceManager;
use rust_k8s_tailscale_panel::k8s::client::build_kube_client;
use rust_k8s_tailscale_panel::k8s::repository::{
    KubeClientBackend, KubeServiceRepository, ServiceRepository,
};
use rust_k8s_tailscale_panel::telemetry::{init_telemetry, log_startup_config};
use rust_k8s_tailscale_panel::{AppConfig, AppState, ReadinessState, build_router};
use tokio::net::TcpListener;
use tokio::signal;
use tracing::{info, warn};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if std::env::args().any(|arg| arg == "--export-openapi") {
        let json = export_openapi_json().context("failed to generate OpenAPI JSON")?;
        let out_path = Path::new("openapi/openapi.json");
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(out_path, format!("{json}\n"))?;
        return Ok(());
    }

    let config = AppConfig::load_from_env().context("failed to load configuration")?;
    init_telemetry(&config.log);
    log_startup_config(&config);

    let bind_addr: SocketAddr = format!("{}:{}", config.server.host, config.server.port)
        .parse()
        .context("invalid server bind address")?;

    let state = build_app_state(config).await;

    let app = build_router(state);
    let listener = TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("failed to bind {bind_addr}"))?;
    info!(%bind_addr, "HTTP server listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP server exited with error")?;

    Ok(())
}

async fn build_app_state(config: AppConfig) -> AppState {
    match build_kube_client(&config.kubernetes).await {
        Ok((client, default_ns)) => {
            let pod_ns_env = std::env::var("POD_NAMESPACE").ok();
            let repo: Arc<dyn ServiceRepository> = Arc::new(KubeServiceRepository::new(
                KubeClientBackend::new(client),
                config.kubernetes.clone(),
                pod_ns_env,
                default_ns,
            ));

            let readiness = match repo.check_readiness().await {
                Ok(scope) => ReadinessState::Ready {
                    discovery_scope: scope.as_str().to_owned(),
                },
                Err(err) => {
                    warn!(error = %err, "initial Kubernetes service discovery probe failed");
                    ReadinessState::NotReady {
                        reason: err.to_string(),
                    }
                }
            };

            let manager = Arc::new(TailscaleServiceManager::new(repo, config.tailscale.clone()));
            AppState::with_manager(config, readiness, manager)
        }
        Err(err) => {
            warn!(error = %err, "Kubernetes client initialization failed");
            AppState::new(
                config,
                ReadinessState::NotReady {
                    reason: err.to_string(),
                },
            )
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sigterm) = signal::unix::signal(signal::unix::SignalKind::terminate()) {
            sigterm.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    info!("shutdown signal received, draining connections");
}
