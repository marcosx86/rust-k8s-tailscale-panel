use async_trait::async_trait;
use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject, GroupVersionKind, ListParams};

use crate::domain::crds::{
    ConnectorListResponse, ProxyClassListResponse, ProxyGroupListResponse, parse_connector,
    parse_proxy_class, parse_proxy_group,
};
use crate::error::AppError;
use crate::k8s::repository::map_kube_error;

/// High-level read-only repository for `tailscale.com/v1alpha1` custom resources.
#[async_trait]
pub trait TailscaleCrdRepository: Send + Sync {
    async fn list_proxy_groups(&self) -> Result<ProxyGroupListResponse, AppError>;
    async fn list_proxy_classes(&self) -> Result<ProxyClassListResponse, AppError>;
    async fn list_connectors(&self) -> Result<ConnectorListResponse, AppError>;

    /// Returns `true` if at least one Tailscale Operator CRD is readable under active RBAC.
    async fn check_capability(&self) -> bool {
        let pg = self
            .list_proxy_groups()
            .await
            .is_ok_and(|res| res.available);
        let pc = self
            .list_proxy_classes()
            .await
            .is_ok_and(|res| res.available);
        let conn = self.list_connectors().await.is_ok_and(|res| res.available);
        pg || pc || conn
    }
}

/// Low-level dynamic CRD listing backend boundary (live `kube::Client` or mock).
#[async_trait]
pub trait KubeCrdBackend: Send + Sync {
    async fn list_dynamic_cluster_resources(
        &self,
        kind: &str,
        plural: &str,
    ) -> Result<Vec<DynamicObject>, AppError>;
}

/// Live `kube::Client`-backed dynamic CRD reader for `tailscale.com/v1alpha1`.
#[derive(Clone)]
pub struct KubeClientCrdBackend {
    client: Client,
}

impl KubeClientCrdBackend {
    pub fn new(client: Client) -> Self {
        Self { client }
    }
}

#[async_trait]
impl KubeCrdBackend for KubeClientCrdBackend {
    async fn list_dynamic_cluster_resources(
        &self,
        kind: &str,
        plural: &str,
    ) -> Result<Vec<DynamicObject>, AppError> {
        let gvk = GroupVersionKind::gvk("tailscale.com", "v1alpha1", kind);
        let ar = ApiResource::from_gvk_with_plural(&gvk, plural);
        let api: Api<DynamicObject> = Api::all_with(self.client.clone(), &ar);
        let list = api
            .list(&ListParams::default())
            .await
            .map_err(map_kube_error)?;
        Ok(list.items)
    }
}

/// Read-only CRD repository that degrades gracefully (`available: false`) on `403` / `404`.
pub struct KubeTailscaleCrdRepository<B> {
    backend: B,
}

impl<B> KubeTailscaleCrdRepository<B> {
    pub fn new(backend: B) -> Self {
        Self { backend }
    }
}

#[async_trait]
impl<B: KubeCrdBackend> TailscaleCrdRepository for KubeTailscaleCrdRepository<B> {
    async fn list_proxy_groups(&self) -> Result<ProxyGroupListResponse, AppError> {
        match self
            .backend
            .list_dynamic_cluster_resources("ProxyGroup", "proxygroups")
            .await
        {
            Ok(objs) => {
                let mut items: Vec<_> = objs.iter().map(parse_proxy_group).collect();
                items.sort_by(|a, b| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                });
                Ok(ProxyGroupListResponse {
                    available: true,
                    items,
                })
            }
            Err(AppError::Forbidden(_)) | Err(AppError::NotFound(_)) => {
                Ok(ProxyGroupListResponse {
                    available: false,
                    items: Vec::new(),
                })
            }
            Err(err) => Err(err),
        }
    }

    async fn list_proxy_classes(&self) -> Result<ProxyClassListResponse, AppError> {
        match self
            .backend
            .list_dynamic_cluster_resources("ProxyClass", "proxyclasses")
            .await
        {
            Ok(objs) => {
                let mut items: Vec<_> = objs.iter().map(parse_proxy_class).collect();
                items.sort_by(|a, b| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                });
                Ok(ProxyClassListResponse {
                    available: true,
                    items,
                })
            }
            Err(AppError::Forbidden(_)) | Err(AppError::NotFound(_)) => {
                Ok(ProxyClassListResponse {
                    available: false,
                    items: Vec::new(),
                })
            }
            Err(err) => Err(err),
        }
    }

    async fn list_connectors(&self) -> Result<ConnectorListResponse, AppError> {
        match self
            .backend
            .list_dynamic_cluster_resources("Connector", "connectors")
            .await
        {
            Ok(objs) => {
                let mut items: Vec<_> = objs.iter().map(parse_connector).collect();
                items.sort_by(|a, b| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                });
                Ok(ConnectorListResponse {
                    available: true,
                    items,
                })
            }
            Err(AppError::Forbidden(_)) | Err(AppError::NotFound(_)) => Ok(ConnectorListResponse {
                available: false,
                items: Vec::new(),
            }),
            Err(err) => Err(err),
        }
    }
}
