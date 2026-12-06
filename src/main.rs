use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use rust_k8s_tailscale_panel::api::ingresses::Capabilities;
use rust_k8s_tailscale_panel::api::openapi::export_openapi_json;
use rust_k8s_tailscale_panel::domain::ingress::TailscaleIngressManager;
use rust_k8s_tailscale_panel::domain::tailscale::TailscaleServiceManager;
use rust_k8s_tailscale_panel::k8s::client::build_kube_client;
use rust_k8s_tailscale_panel::k8s::crd_repository::{
    KubeClientCrdBackend, KubeTailscaleCrdRepository, TailscaleCrdRepository,
};
use rust_k8s_tailscale_panel::k8s::ingress_repository::{
    IngressRepository, KubeClientIngressBackend, KubeIngressRepository,
};
use rust_k8s_tailscale_panel::k8s::repository::{
    KubeClientBackend, KubeServiceRepository, ServiceRepository,
};
use rust_k8s_tailscale_panel::k8s::watcher::{EventHub, spawn_service_watchers};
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
                KubeClientBackend::new(client.clone()),
                config.kubernetes.clone(),
                pod_ns_env.clone(),
                default_ns.clone(),
            ));

            let (readiness, discovered_scope) = match repo.check_readiness().await {
                Ok(scope) => (
                    ReadinessState::Ready {
                        discovery_scope: scope.as_str().to_owned(),
                    },
                    Some(scope),
                ),
                Err(err) => {
                    warn!(error = %err, "initial Kubernetes service discovery probe failed");
                    (
                        ReadinessState::NotReady {
                            reason: err.to_string(),
                        },
                        None,
                    )
                }
            };

            let manager = Arc::new(TailscaleServiceManager::new(repo, config.tailscale.clone()));
            let ingress_repo: Arc<dyn IngressRepository> = Arc::new(KubeIngressRepository::new(
                KubeClientIngressBackend::new(client.clone()),
                config.kubernetes.clone(),
                pod_ns_env.clone(),
                default_ns.clone(),
            ));
            let ingress_manager = Arc::new(TailscaleIngressManager::new(
                ingress_repo,
                config.tailscale.clone(),
            ));
            let ingress_capable = ingress_manager.check_capability().await;
            if !ingress_capable {
                info!("Ingress listing returned 403 Forbidden; Ingress tab disabled gracefully");
            }

            let crd_repo: Arc<dyn TailscaleCrdRepository> = Arc::new(
                KubeTailscaleCrdRepository::new(KubeClientCrdBackend::new(client.clone())),
            );
            let crds_capable = crd_repo.check_capability().await;
            if !crds_capable {
                info!(
                    "Tailscale Operator CRDs unavailable or 403 Forbidden; CRD discovery disabled gracefully"
                );
            }

            let mut app_state = AppState::with_manager(config.clone(), readiness, manager)
                .with_ingress_manager(ingress_manager)
                .with_crd_repo(crd_repo)
                .with_capabilities(Capabilities {
                    ingress: ingress_capable,
                    crds: crds_capable,
                });

            if config.ui.sse_enabled
                && let Some(scope) = discovered_scope
            {
                let hub = Arc::new(EventHub::new());
                spawn_service_watchers(
                    client,
                    scope,
                    config.kubernetes,
                    config.tailscale,
                    pod_ns_env,
                    default_ns,
                    hub.clone(),
                );
                app_state = app_state.with_event_hub(hub);
            }

            app_state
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
