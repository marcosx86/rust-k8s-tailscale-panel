use async_trait::async_trait;
use k8s_openapi::api::core::v1::Service;
use kube::Client;
use kube::api::{Api, ListParams, Patch, PatchParams, PostParams};
use serde_json::Value;

use crate::config::KubernetesConfig;
use crate::domain::service::{DiscoveryScope, ServiceListResult, filter_and_sort_services};
use crate::error::AppError;
use crate::k8s::client::resolve_fallback_namespaces;

/// Mutation payload applied to a Kubernetes `v1/Service`.
#[derive(Debug, Clone)]
pub enum ServiceMutation {
    Replace(Box<Service>),
    MergePatch(Value),
}

/// High-level Service repository used by domain services and HTTP handlers.
#[async_trait]
pub trait ServiceRepository: Send + Sync {
    async fn list_services(&self) -> Result<ServiceListResult, AppError>;
    async fn get_service(&self, namespace: &str, name: &str) -> Result<Service, AppError>;
    async fn mutate_service(
        &self,
        namespace: &str,
        name: &str,
        mutation: &ServiceMutation,
    ) -> Result<Service, AppError>;
    async fn check_readiness(&self) -> Result<DiscoveryScope, AppError>;
}

/// Low-level Kubernetes Service backend boundary (real `kube::Client` or test mock).
#[async_trait]
pub trait KubeServiceBackend: Send + Sync {
    async fn list_all_services(&self) -> Result<Vec<Service>, AppError>;
    async fn list_namespaced_services(&self, namespace: &str) -> Result<Vec<Service>, AppError>;
    async fn get_service(&self, namespace: &str, name: &str) -> Result<Service, AppError>;
    async fn mutate_service(
        &self,
        namespace: &str,
        name: &str,
        mutation: &ServiceMutation,
    ) -> Result<Service, AppError>;
}

/// Live `kube::Client`-backed implementation of [`KubeServiceBackend`].
#[derive(Clone)]
pub struct KubeClientBackend {
    client: Client,
}

impl KubeClientBackend {
    pub fn new(client: Client) -> Self {
        Self { client }
    }
}

#[async_trait]
impl KubeServiceBackend for KubeClientBackend {
    async fn list_all_services(&self) -> Result<Vec<Service>, AppError> {
        let api: Api<Service> = Api::all(self.client.clone());
        let list = api
            .list(&ListParams::default())
            .await
            .map_err(map_kube_error)?;
        Ok(list.items)
    }

    async fn list_namespaced_services(&self, namespace: &str) -> Result<Vec<Service>, AppError> {
        let api: Api<Service> = Api::namespaced(self.client.clone(), namespace);
        let list = api
            .list(&ListParams::default())
            .await
            .map_err(map_kube_error)?;
        Ok(list.items)
    }

    async fn get_service(&self, namespace: &str, name: &str) -> Result<Service, AppError> {
        let api: Api<Service> = Api::namespaced(self.client.clone(), namespace);
        api.get(name).await.map_err(map_kube_error)
    }

    async fn mutate_service(
        &self,
        namespace: &str,
        name: &str,
        mutation: &ServiceMutation,
    ) -> Result<Service, AppError> {
        let api: Api<Service> = Api::namespaced(self.client.clone(), namespace);
        match mutation {
            ServiceMutation::Replace(service) => api
                .replace(name, &PostParams::default(), service)
                .await
                .map_err(map_kube_error),
            ServiceMutation::MergePatch(patch) => api
                .patch(name, &PatchParams::default(), &Patch::Merge(patch))
                .await
                .map_err(map_kube_error),
        }
    }
}

/// Repository implementing cluster-first discovery with automatic `403 Forbidden` fallback.
pub struct KubeServiceRepository<B> {
    backend: B,
    k8s_config: KubernetesConfig,
    pod_ns_env: Option<String>,
    kubeconfig_default_ns: Option<String>,
}

impl<B> KubeServiceRepository<B> {
    pub fn new(
        backend: B,
        k8s_config: KubernetesConfig,
        pod_ns_env: Option<String>,
        kubeconfig_default_ns: Option<String>,
    ) -> Self {
        Self {
            backend,
            k8s_config,
            pod_ns_env,
            kubeconfig_default_ns,
        }
    }
}

#[async_trait]
impl<B: KubeServiceBackend> ServiceRepository for KubeServiceRepository<B> {
    async fn list_services(&self) -> Result<ServiceListResult, AppError> {
        match self.backend.list_all_services().await {
            Ok(services) => {
                let sorted =
                    filter_and_sort_services(services, &self.k8s_config.exclude_namespaces);
                Ok(ServiceListResult {
                    discovery_scope: DiscoveryScope::Cluster,
                    namespaces: Vec::new(),
                    warnings: Vec::new(),
                    services: sorted,
                })
            }
            Err(AppError::Forbidden(_)) => self.list_by_fallback_namespaces().await,
            Err(err) => Err(err),
        }
    }

    async fn get_service(&self, namespace: &str, name: &str) -> Result<Service, AppError> {
        self.backend.get_service(namespace, name).await
    }

    async fn mutate_service(
        &self,
        namespace: &str,
        name: &str,
        mutation: &ServiceMutation,
    ) -> Result<Service, AppError> {
        self.backend.mutate_service(namespace, name, mutation).await
    }

    async fn check_readiness(&self) -> Result<DiscoveryScope, AppError> {
        let result = self.list_services().await?;
        Ok(result.discovery_scope)
    }
}

impl<B: KubeServiceBackend> KubeServiceRepository<B> {
    async fn list_by_fallback_namespaces(&self) -> Result<ServiceListResult, AppError> {
        let namespaces = resolve_fallback_namespaces(
            &self.k8s_config,
            self.pod_ns_env.as_deref(),
            self.kubeconfig_default_ns.as_deref(),
        );

        if namespaces.is_empty() {
            return Err(AppError::Forbidden(
                "cluster-wide Service listing is forbidden and no fallback namespaces remain after exclusions"
                    .to_owned(),
            ));
        }

        let mut collected = Vec::new();
        let mut warnings = Vec::new();
        let mut succeeded_namespaces = 0usize;

        for ns in &namespaces {
            match self.backend.list_namespaced_services(ns).await {
                Ok(mut items) => {
                    succeeded_namespaces += 1;
                    collected.append(&mut items);
                }
                Err(AppError::Forbidden(msg)) => {
                    warnings.push(format!(
                        "namespace '{ns}' skipped due to 403 Forbidden: {msg}"
                    ));
                }
                Err(err) => return Err(err),
            }
        }

        if succeeded_namespaces == 0 {
            return Err(AppError::Forbidden(format!(
                "Service listing forbidden across all candidate namespaces: {}",
                namespaces.join(", ")
            )));
        }

        let sorted = filter_and_sort_services(collected, &self.k8s_config.exclude_namespaces);
        Ok(ServiceListResult {
            discovery_scope: DiscoveryScope::Namespaced,
            namespaces,
            warnings,
            services: sorted,
        })
    }
}

pub(crate) fn map_kube_error(err: kube::Error) -> AppError {
    match err {
        kube::Error::Api(api_err) => match api_err.code {
            403 => AppError::Forbidden(api_err.message),
            404 => AppError::NotFound(api_err.message),
            409 => AppError::Conflict {
                code: "conflict".to_owned(),
                message: api_err.message,
                details: None,
            },
            code => AppError::Upstream(format!(
                "kubernetes API error ({code}): {}",
                api_err.message
            )),
        },
        other => AppError::Upstream(format!("kubernetes client error: {other}")),
    }
}
