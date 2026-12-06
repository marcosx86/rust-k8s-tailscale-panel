use async_trait::async_trait;
use k8s_openapi::api::networking::v1::Ingress;
use kube::Client;
use kube::api::{Api, ListParams, Patch, PatchParams, PostParams};
use serde_json::Value;

use crate::config::KubernetesConfig;
use crate::domain::ingress::{IngressListResult, filter_and_sort_ingresses};
use crate::domain::service::DiscoveryScope;
use crate::error::AppError;
use crate::k8s::client::resolve_fallback_namespaces;
use crate::k8s::repository::map_kube_error;

/// Mutation payload applied to a Kubernetes `networking.k8s.io/v1` `Ingress`.
#[derive(Debug, Clone)]
pub enum IngressMutation {
    Replace(Box<Ingress>),
    MergePatch(Value),
}

/// High-level Ingress repository used by [`crate::domain::ingress::TailscaleIngressManager`].
#[async_trait]
pub trait IngressRepository: Send + Sync {
    async fn list_ingresses(&self) -> Result<IngressListResult, AppError>;
    async fn get_ingress(&self, namespace: &str, name: &str) -> Result<Ingress, AppError>;
    async fn mutate_ingress(
        &self,
        namespace: &str,
        name: &str,
        mutation: &IngressMutation,
    ) -> Result<Ingress, AppError>;
}

/// Low-level Kubernetes Ingress backend boundary (real `kube::Client` or mock).
#[async_trait]
pub trait KubeIngressBackend: Send + Sync {
    async fn list_all_ingresses(&self) -> Result<Vec<Ingress>, AppError>;
    async fn list_namespaced_ingresses(&self, namespace: &str) -> Result<Vec<Ingress>, AppError>;
    async fn get_ingress(&self, namespace: &str, name: &str) -> Result<Ingress, AppError>;
    async fn mutate_ingress(
        &self,
        namespace: &str,
        name: &str,
        mutation: &IngressMutation,
    ) -> Result<Ingress, AppError>;
}

/// Live `kube::Client`-backed implementation of [`KubeIngressBackend`].
#[derive(Clone)]
pub struct KubeClientIngressBackend {
    client: Client,
}

impl KubeClientIngressBackend {
    pub fn new(client: Client) -> Self {
        Self { client }
    }
}

#[async_trait]
impl KubeIngressBackend for KubeClientIngressBackend {
    async fn list_all_ingresses(&self) -> Result<Vec<Ingress>, AppError> {
        let api: Api<Ingress> = Api::all(self.client.clone());
        let list = api
            .list(&ListParams::default())
            .await
            .map_err(map_kube_error)?;
        Ok(list.items)
    }

    async fn list_namespaced_ingresses(&self, namespace: &str) -> Result<Vec<Ingress>, AppError> {
        let api: Api<Ingress> = Api::namespaced(self.client.clone(), namespace);
        let list = api
            .list(&ListParams::default())
            .await
            .map_err(map_kube_error)?;
        Ok(list.items)
    }

    async fn get_ingress(&self, namespace: &str, name: &str) -> Result<Ingress, AppError> {
        let api: Api<Ingress> = Api::namespaced(self.client.clone(), namespace);
        api.get(name).await.map_err(map_kube_error)
    }

    async fn mutate_ingress(
        &self,
        namespace: &str,
        name: &str,
        mutation: &IngressMutation,
    ) -> Result<Ingress, AppError> {
        let api: Api<Ingress> = Api::namespaced(self.client.clone(), namespace);
        match mutation {
            IngressMutation::Replace(ingress) => api
                .replace(name, &PostParams::default(), ingress)
                .await
                .map_err(map_kube_error),
            IngressMutation::MergePatch(patch) => api
                .patch(name, &PatchParams::default(), &Patch::Merge(patch))
                .await
                .map_err(map_kube_error),
        }
    }
}

/// Repository implementing cluster-first Ingress discovery with automatic `403` fallback.
pub struct KubeIngressRepository<B> {
    backend: B,
    k8s_config: KubernetesConfig,
    pod_ns_env: Option<String>,
    kubeconfig_default_ns: Option<String>,
}

impl<B> KubeIngressRepository<B> {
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
impl<B: KubeIngressBackend> IngressRepository for KubeIngressRepository<B> {
    async fn list_ingresses(&self) -> Result<IngressListResult, AppError> {
        match self.backend.list_all_ingresses().await {
            Ok(ingresses) => {
                let sorted =
                    filter_and_sort_ingresses(ingresses, &self.k8s_config.exclude_namespaces);
                Ok(IngressListResult {
                    discovery_scope: DiscoveryScope::Cluster,
                    namespaces: Vec::new(),
                    warnings: Vec::new(),
                    ingresses: sorted,
                })
            }
            Err(AppError::Forbidden(_)) => self.list_by_fallback_namespaces().await,
            Err(err) => Err(err),
        }
    }

    async fn get_ingress(&self, namespace: &str, name: &str) -> Result<Ingress, AppError> {
        self.backend.get_ingress(namespace, name).await
    }

    async fn mutate_ingress(
        &self,
        namespace: &str,
        name: &str,
        mutation: &IngressMutation,
    ) -> Result<Ingress, AppError> {
        self.backend.mutate_ingress(namespace, name, mutation).await
    }
}

impl<B: KubeIngressBackend> KubeIngressRepository<B> {
    async fn list_by_fallback_namespaces(&self) -> Result<IngressListResult, AppError> {
        let namespaces = resolve_fallback_namespaces(
            &self.k8s_config,
            self.pod_ns_env.as_deref(),
            self.kubeconfig_default_ns.as_deref(),
        );

        if namespaces.is_empty() {
            return Err(AppError::Forbidden(
                "cluster-wide Ingress listing is forbidden and no fallback namespaces remain"
                    .to_owned(),
            ));
        }

        let mut collected = Vec::new();
        let mut warnings = Vec::new();
        let mut succeeded = 0usize;

        for ns in &namespaces {
            match self.backend.list_namespaced_ingresses(ns).await {
                Ok(mut items) => {
                    succeeded += 1;
                    collected.append(&mut items);
                }
                Err(AppError::Forbidden(msg)) => {
                    warnings.push(format!(
                        "ingress namespace '{ns}' skipped due to 403 Forbidden: {msg}"
                    ));
                }
                Err(err) => return Err(err),
            }
        }

        if succeeded == 0 {
            return Err(AppError::Forbidden(format!(
                "Ingress listing forbidden across all candidate namespaces: {}",
                namespaces.join(", ")
            )));
        }

        let sorted = filter_and_sort_ingresses(collected, &self.k8s_config.exclude_namespaces);
        Ok(IngressListResult {
            discovery_scope: DiscoveryScope::Namespaced,
            namespaces,
            warnings,
            ingresses: sorted,
        })
    }
}
