use std::collections::HashSet;
use std::fs;

use kube::Client;
use kube::config::{KubeConfigOptions, Kubeconfig};

use crate::config::{K8sMode, KubernetesConfig};
use crate::error::AppError;

/// Builds a Kubernetes [`Client`] according to [`KubernetesConfig::mode`], returning
/// the initialized client and any kubeconfig default namespace (when known).
pub async fn build_kube_client(
    config: &KubernetesConfig,
) -> Result<(Client, Option<String>), AppError> {
    match config.mode {
        K8sMode::InCluster => {
            let kube_cfg = kube::Config::incluster().map_err(|err| {
                AppError::NotReady(format!("in-cluster kubernetes config unavailable: {err}"))
            })?;
            let default_ns = Some(kube_cfg.default_namespace.clone());
            let client = Client::try_from(kube_cfg).map_err(|err| {
                AppError::NotReady(format!("failed to construct kubernetes client: {err}"))
            })?;
            Ok((client, default_ns))
        }
        K8sMode::Kubeconfig => build_from_kubeconfig(config).await,
        K8sMode::Auto => match kube::Config::incluster() {
            Ok(kube_cfg) => {
                let default_ns = Some(kube_cfg.default_namespace.clone());
                let client = Client::try_from(kube_cfg).map_err(|err| {
                    AppError::NotReady(format!("failed to construct kubernetes client: {err}"))
                })?;
                Ok((client, default_ns))
            }
            Err(_) => build_from_kubeconfig(config).await,
        },
    }
}

async fn build_from_kubeconfig(
    config: &KubernetesConfig,
) -> Result<(Client, Option<String>), AppError> {
    let options = KubeConfigOptions {
        context: config.context.clone(),
        ..Default::default()
    };

    let kube_cfg = match &config.kubeconfig_path {
        Some(path) => {
            let kubeconfig = Kubeconfig::read_from(path).map_err(|err| {
                AppError::NotReady(format!(
                    "failed to read kubeconfig '{}': {err}",
                    path.display()
                ))
            })?;
            kube::Config::from_custom_kubeconfig(kubeconfig, &options)
                .await
                .map_err(|err| {
                    AppError::NotReady(format!(
                        "failed to load kubeconfig '{}': {err}",
                        path.display()
                    ))
                })?
        }
        None => kube::Config::from_kubeconfig(&options)
            .await
            .map_err(|err| {
                AppError::NotReady(format!("failed to load default kubeconfig: {err}"))
            })?,
    };

    let default_ns = Some(kube_cfg.default_namespace.clone());
    let client = Client::try_from(kube_cfg).map_err(|err| {
        AppError::NotReady(format!("failed to construct kubernetes client: {err}"))
    })?;
    Ok((client, default_ns))
}

/// Resolves fallback namespaces when cluster-wide Service listing returns `403 Forbidden`.
///
/// Order:
/// 1. `config.namespaces` (if non-empty)
/// 2. Contents of `config.pod_namespace_path`
/// 3. `pod_ns_env` (e.g. `POD_NAMESPACE`)
/// 4. `kubeconfig_default_ns`
/// 5. `"default"`
pub fn resolve_fallback_namespaces(
    config: &KubernetesConfig,
    pod_ns_env: Option<&str>,
    kubeconfig_default_ns: Option<&str>,
) -> Vec<String> {
    let excluded: HashSet<&str> = config
        .exclude_namespaces
        .iter()
        .map(String::as_str)
        .collect();

    let candidates: Vec<String> = if !config.namespaces.is_empty() {
        config.namespaces.clone()
    } else if let Some(pod_file_ns) = read_trimmed_file(&config.pod_namespace_path) {
        vec![pod_file_ns]
    } else if let Some(env_ns) = pod_ns_env.map(str::trim).filter(|s| !s.is_empty()) {
        vec![env_ns.to_owned()]
    } else if let Some(kc_ns) = kubeconfig_default_ns
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        vec![kc_ns.to_owned()]
    } else {
        vec!["default".to_owned()]
    };

    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .map(|ns| ns.trim().to_owned())
        .filter(|ns| !ns.is_empty() && !excluded.contains(ns.as_str()) && seen.insert(ns.clone()))
        .collect()
}

fn read_trimmed_file(path: &std::path::Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}
