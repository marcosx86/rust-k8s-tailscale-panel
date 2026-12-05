use std::net::SocketAddr;

use anyhow::Context;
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
    let config = AppConfig::load_from_env().context("failed to load configuration")?;
    init_telemetry(&config.log);
    log_startup_config(&config);

    let bind_addr: SocketAddr = format!("{}:{}", config.server.host, config.server.port)
        .parse()
        .context("invalid server bind address")?;

    let readiness = probe_initial_readiness(&config).await;
    let state = AppState::new(config, readiness);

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

async fn probe_initial_readiness(config: &AppConfig) -> ReadinessState {
    match build_kube_client(&config.kubernetes).await {
        Ok((client, default_ns)) => {
            let pod_ns_env = std::env::var("POD_NAMESPACE").ok();
            let repo = KubeServiceRepository::new(
                KubeClientBackend::new(client),
                config.kubernetes.clone(),
                pod_ns_env,
                default_ns,
            );
            match repo.check_readiness().await {
                Ok(scope) => ReadinessState::Ready {
                    discovery_scope: scope.as_str().to_owned(),
                },
                Err(err) => {
                    warn!(error = %err, "initial Kubernetes service discovery probe failed");
                    ReadinessState::NotReady {
                        reason: err.to_string(),
                    }
                }
            }
        }
        Err(err) => {
            warn!(error = %err, "Kubernetes client initialization failed");
            ReadinessState::NotReady {
                reason: err.to_string(),
            }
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
