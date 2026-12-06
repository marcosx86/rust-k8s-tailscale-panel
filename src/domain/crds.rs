use kube::api::DynamicObject;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

/// Summary of a cluster-scoped `tailscale.com/v1alpha1` `ProxyGroup`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ProxyGroupSummary {
    pub name: String,
    pub group_type: String,
    pub replicas: u32,
    pub ready_replicas: u32,
    pub status_ready: bool,
}

/// Summary of a cluster-scoped `tailscale.com/v1alpha1` `ProxyClass`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ProxyClassSummary {
    pub name: String,
    pub ready: bool,
    pub metrics_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_message: Option<String>,
}

/// Summary of a cluster-scoped `tailscale.com/v1alpha1` `Connector`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ConnectorSummary {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    pub subnet_routes: Vec<String>,
    pub is_exit_node: bool,
    pub app_connector_routes: Vec<String>,
    pub tailnet_ips: Vec<String>,
    pub ready: bool,
}

/// Envelope for `GET /api/v1/tailscale/proxy-groups`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ProxyGroupListResponse {
    pub available: bool,
    pub items: Vec<ProxyGroupSummary>,
}

/// Envelope for `GET /api/v1/tailscale/proxy-classes`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ProxyClassListResponse {
    pub available: bool,
    pub items: Vec<ProxyClassSummary>,
}

/// Envelope for `GET /api/v1/tailscale/connectors`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct ConnectorListResponse {
    pub available: bool,
    pub items: Vec<ConnectorSummary>,
}

/// Parses a dynamic `ProxyGroup` (`tailscale.com/v1alpha1`) object into [`ProxyGroupSummary`].
pub fn parse_proxy_group(obj: &DynamicObject) -> ProxyGroupSummary {
    let name = obj.metadata.name.clone().unwrap_or_default();
    let spec = &obj.data["spec"];
    let status = &obj.data["status"];

    let group_type = spec["type"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("unknown")
        .to_owned();

    let replicas = spec["replicas"].as_u64().unwrap_or(2) as u32;
    let ready_replicas = status["devices"]
        .as_array()
        .map(|arr| arr.len() as u32)
        .unwrap_or(0);

    let status_ready = has_ready_condition(status);

    ProxyGroupSummary {
        name,
        group_type,
        replicas,
        ready_replicas,
        status_ready,
    }
}

/// Parses a dynamic `ProxyClass` (`tailscale.com/v1alpha1`) object into [`ProxyClassSummary`].
pub fn parse_proxy_class(obj: &DynamicObject) -> ProxyClassSummary {
    let name = obj.metadata.name.clone().unwrap_or_default();
    let spec = &obj.data["spec"];
    let status = &obj.data["status"];

    let metrics_enabled = spec["metrics"]["enable"].as_bool().unwrap_or(false);
    let ready = has_ready_condition(status);
    let status_message = find_ready_condition(status)
        .and_then(|c| c["message"].as_str())
        .map(str::to_owned);

    ProxyClassSummary {
        name,
        ready,
        metrics_enabled,
        status_message,
    }
}

/// Parses a dynamic `Connector` (`tailscale.com/v1alpha1`) object into [`ConnectorSummary`].
pub fn parse_connector(obj: &DynamicObject) -> ConnectorSummary {
    let name = obj.metadata.name.clone().unwrap_or_default();
    let spec = &obj.data["spec"];
    let status = &obj.data["status"];

    let hostname = spec["hostname"]
        .as_str()
        .or_else(|| status["hostname"].as_str())
        .map(str::to_owned);

    let subnet_routes = extract_string_array(&spec["subnetRouter"]["advertiseRoutes"]);
    let is_exit_node = spec["exitNode"].as_bool().unwrap_or(false)
        || status["isExitNode"].as_bool().unwrap_or(false);

    let app_connector_routes = spec["appConnector"]["routes"]
        .as_array()
        .or_else(|| spec["appConnector"].as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    let tailnet_ips = extract_string_array(&status["tailnetIPs"]);
    let ready = has_ready_condition(status);

    ConnectorSummary {
        name,
        hostname,
        subnet_routes,
        is_exit_node,
        app_connector_routes,
        tailnet_ips,
        ready,
    }
}

fn find_ready_condition(status: &Value) -> Option<&Value> {
    status["conditions"].as_array()?.iter().find(|cond| {
        cond["type"].as_str().is_some_and(|t| {
            t.eq_ignore_ascii_case("ProxyGroupReady")
                || t.eq_ignore_ascii_case("ProxyClassReady")
                || t.eq_ignore_ascii_case("ConnectorReady")
                || t.eq_ignore_ascii_case("Ready")
        })
    })
}

fn has_ready_condition(status: &Value) -> bool {
    find_ready_condition(status)
        .and_then(|c| c["status"].as_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("True"))
}

fn extract_string_array(val: &Value) -> Vec<String> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}
