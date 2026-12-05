use tracing::info;
use tracing_subscriber::EnvFilter;

use crate::config::{AppConfig, LogConfig, LogFormat};

/// Initializes structured `tracing` subscriber respecting `RUST_LOG` or `log.level`.
pub fn init_telemetry(log: &LogConfig) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(&log.level));

    match log.format {
        LogFormat::Pretty => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .pretty()
                .try_init();
        }
        LogFormat::Json => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .json()
                .try_init();
        }
    }
}

/// Logs non-sensitive startup diagnostics. Never emits tokens, keys, or kubeconfig contents.
pub fn log_startup_config(config: &AppConfig) {
    info!(
        host = %config.server.host,
        port = config.server.port,
        k8s_mode = ?config.kubernetes.mode,
        k8s_context = ?config.kubernetes.context,
        configured_namespaces = ?config.kubernetes.namespaces,
        excluded_namespaces = ?config.kubernetes.exclude_namespaces,
        tailscale_class = %config.tailscale.load_balancer_class,
        poll_interval_ms = config.ui.poll_interval_ms,
        poll_timeout_ms = config.ui.poll_timeout_ms,
        "starting rust-k8s-tailscale-panel"
    );
}
