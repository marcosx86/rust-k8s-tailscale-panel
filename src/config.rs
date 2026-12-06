use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::AppError;

const DEFAULT_POD_NAMESPACE_PATH: &str = "/var/run/secrets/kubernetes.io/serviceaccount/namespace";

/// Root configuration for `rust-k8s-tailscale-panel`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppConfig {
    pub server: ServerConfig,
    pub log: LogConfig,
    pub kubernetes: KubernetesConfig,
    pub tailscale: TailscaleConfig,
    pub ui: UiConfig,
}

/// HTTP server bind settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: "0.0.0.0".to_owned(),
            port: 8080,
        }
    }
}

/// Structured logging configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LogConfig {
    pub level: String,
    pub format: LogFormat,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: "info".to_owned(),
            format: LogFormat::Pretty,
        }
    }
}

/// Output format for `tracing` subscriber logs.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LogFormat {
    #[default]
    Pretty,
    Json,
}

impl LogFormat {
    fn parse(raw: &str) -> Result<Self, AppError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pretty" => Ok(Self::Pretty),
            "json" => Ok(Self::Json),
            other => Err(AppError::Config(format!(
                "invalid log format '{other}'; expected 'pretty' or 'json'"
            ))),
        }
    }
}

/// Kubernetes client initialization and Service discovery settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct KubernetesConfig {
    pub mode: K8sMode,
    pub kubeconfig_path: Option<PathBuf>,
    pub context: Option<String>,
    pub namespaces: Vec<String>,
    pub exclude_namespaces: Vec<String>,
    pub pod_namespace_path: PathBuf,
}

impl Default for KubernetesConfig {
    fn default() -> Self {
        Self {
            mode: K8sMode::Auto,
            kubeconfig_path: None,
            context: None,
            namespaces: Vec::new(),
            exclude_namespaces: Vec::new(),
            pod_namespace_path: PathBuf::from(DEFAULT_POD_NAMESPACE_PATH),
        }
    }
}

/// Kubernetes client initialization mode.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum K8sMode {
    #[default]
    Auto,
    InCluster,
    Kubeconfig,
}

impl K8sMode {
    fn parse(raw: &str) -> Result<Self, AppError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "in_cluster" => Ok(Self::InCluster),
            "kubeconfig" => Ok(Self::Kubeconfig),
            other => Err(AppError::Config(format!(
                "invalid kubernetes mode '{other}'; expected 'auto', 'in_cluster', or 'kubeconfig'"
            ))),
        }
    }
}

/// Tailscale LoadBalancer class and state-preservation annotations.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TailscaleConfig {
    pub load_balancer_class: String,
    pub previous_type_annotation: String,
    pub previous_node_ports_annotation: String,
}

impl Default for TailscaleConfig {
    fn default() -> Self {
        Self {
            load_balancer_class: "tailscale".to_owned(),
            previous_type_annotation: "tailscale-panel.io/previous-type".to_owned(),
            previous_node_ports_annotation: "tailscale-panel.io/previous-node-ports".to_owned(),
        }
    }
}

/// Embedded UI polling configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UiConfig {
    pub poll_interval_ms: u64,
    pub poll_timeout_ms: u64,
    pub sse_enabled: bool,
    pub sse_heartbeat_ms: u64,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            poll_interval_ms: 2000,
            poll_timeout_ms: 120_000,
            sse_enabled: true,
            sse_heartbeat_ms: 15_000,
        }
    }
}

/// Optional highest-precedence overrides (used by CLI wiring and tests).
#[derive(Debug, Clone, Default)]
pub struct ConfigOverrides {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub log_level: Option<String>,
    pub log_format: Option<LogFormat>,
    pub k8s_mode: Option<K8sMode>,
    pub kubeconfig_path: Option<PathBuf>,
    pub context: Option<String>,
    pub namespaces: Option<Vec<String>>,
    pub exclude_namespaces: Option<Vec<String>>,
    pub pod_namespace_path: Option<PathBuf>,
    pub load_balancer_class: Option<String>,
    pub previous_type_annotation: Option<String>,
    pub previous_node_ports_annotation: Option<String>,
    pub poll_interval_ms: Option<u64>,
    pub poll_timeout_ms: Option<u64>,
    pub sse_enabled: Option<bool>,
    pub sse_heartbeat_ms: Option<u64>,
}

/// Validates a Kubernetes DNS-1123 label (`1..=63` lowercase alphanumeric or `-`, starting/ending alphanumeric).
pub fn is_valid_dns_1123_label(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > 63 {
        return false;
    }
    let is_alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    if !is_alnum(bytes[0]) || !is_alnum(bytes[bytes.len() - 1]) {
        return false;
    }
    bytes.iter().all(|&b| is_alnum(b) || b == b'-')
}

impl AppConfig {
    /// Loads configuration from `.env`, `TS_PANEL_CONFIG` / `config.toml`, process env, and defaults.
    pub fn load_from_env() -> Result<Self, AppError> {
        let _ = dotenvy::dotenv();
        let env_vars: HashMap<String, String> = std::env::vars().collect();

        let toml_path = env_vars
            .get("TS_PANEL_CONFIG")
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                let default_path = Path::new("config.toml");
                default_path.exists().then(|| default_path.to_path_buf())
            });

        Self::load_from_sources(toml_path.as_deref(), &env_vars, None)
    }

    /// Loads configuration with deterministic 4-tier precedence:
    /// 1. Defaults -> 2. TOML file -> 3. `TS_PANEL__*` env vars -> 4. `overrides`.
    pub fn load_from_sources(
        toml_path: Option<&Path>,
        env_vars: &HashMap<String, String>,
        overrides: Option<ConfigOverrides>,
    ) -> Result<Self, AppError> {
        let mut config = Self::default();

        if let Some(path) = toml_path {
            let content = fs::read_to_string(path).map_err(|err| {
                AppError::Config(format!(
                    "failed to read config file '{}': {err}",
                    path.display()
                ))
            })?;
            config = toml::from_str(&content).map_err(|err| {
                AppError::Config(format!(
                    "failed to parse TOML config '{}': {err}",
                    path.display()
                ))
            })?;
        }

        config.apply_env_vars(env_vars)?;

        if let Some(ov) = overrides {
            config.apply_overrides(ov);
        }

        config.normalize_and_validate()?;
        Ok(config)
    }

    fn apply_env_vars(&mut self, env_vars: &HashMap<String, String>) -> Result<(), AppError> {
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__SERVER__HOST") {
            self.server.host = v;
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__SERVER__PORT") {
            self.server.port = parse_u16("TS_PANEL__SERVER__PORT", &v)?;
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__LOG__LEVEL") {
            self.log.level = v;
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__LOG__FORMAT") {
            self.log.format = LogFormat::parse(&v)?;
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__KUBERNETES__MODE") {
            self.kubernetes.mode = K8sMode::parse(&v)?;
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__KUBERNETES__KUBECONFIG_PATH") {
            self.kubernetes.kubeconfig_path = Some(PathBuf::from(v));
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__KUBERNETES__CONTEXT") {
            self.kubernetes.context = Some(v);
        }
        if let Some(raw) = env_vars.get("TS_PANEL__KUBERNETES__NAMESPACES") {
            self.kubernetes.namespaces = split_csv(raw);
        }
        if let Some(raw) = env_vars.get("TS_PANEL__KUBERNETES__EXCLUDE_NAMESPACES") {
            self.kubernetes.exclude_namespaces = split_csv(raw);
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__KUBERNETES__POD_NAMESPACE_PATH") {
            self.kubernetes.pod_namespace_path = PathBuf::from(v);
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__TAILSCALE__LOAD_BALANCER_CLASS") {
            self.tailscale.load_balancer_class = v;
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__TAILSCALE__PREVIOUS_TYPE_ANNOTATION") {
            self.tailscale.previous_type_annotation = v;
        }
        if let Some(v) = non_empty_env(
            env_vars,
            "TS_PANEL__TAILSCALE__PREVIOUS_NODE_PORTS_ANNOTATION",
        ) {
            self.tailscale.previous_node_ports_annotation = v;
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__UI__POLL_INTERVAL_MS") {
            self.ui.poll_interval_ms = parse_u64("TS_PANEL__UI__POLL_INTERVAL_MS", &v)?;
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__UI__POLL_TIMEOUT_MS") {
            self.ui.poll_timeout_ms = parse_u64("TS_PANEL__UI__POLL_TIMEOUT_MS", &v)?;
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__UI__SSE_ENABLED") {
            self.ui.sse_enabled = parse_bool("TS_PANEL__UI__SSE_ENABLED", &v)?;
        }
        if let Some(v) = non_empty_env(env_vars, "TS_PANEL__UI__SSE_HEARTBEAT_MS") {
            self.ui.sse_heartbeat_ms = parse_u64("TS_PANEL__UI__SSE_HEARTBEAT_MS", &v)?;
        }
        Ok(())
    }

    fn apply_overrides(&mut self, ov: ConfigOverrides) {
        if let Some(v) = ov.host {
            self.server.host = v;
        }
        if let Some(v) = ov.port {
            self.server.port = v;
        }
        if let Some(v) = ov.log_level {
            self.log.level = v;
        }
        if let Some(v) = ov.log_format {
            self.log.format = v;
        }
        if let Some(v) = ov.k8s_mode {
            self.kubernetes.mode = v;
        }
        if let Some(v) = ov.kubeconfig_path {
            self.kubernetes.kubeconfig_path = Some(v);
        }
        if let Some(v) = ov.context {
            self.kubernetes.context = Some(v);
        }
        if let Some(v) = ov.namespaces {
            self.kubernetes.namespaces = v;
        }
        if let Some(v) = ov.exclude_namespaces {
            self.kubernetes.exclude_namespaces = v;
        }
        if let Some(v) = ov.pod_namespace_path {
            self.kubernetes.pod_namespace_path = v;
        }
        if let Some(v) = ov.load_balancer_class {
            self.tailscale.load_balancer_class = v;
        }
        if let Some(v) = ov.previous_type_annotation {
            self.tailscale.previous_type_annotation = v;
        }
        if let Some(v) = ov.previous_node_ports_annotation {
            self.tailscale.previous_node_ports_annotation = v;
        }
        if let Some(v) = ov.poll_interval_ms {
            self.ui.poll_interval_ms = v;
        }
        if let Some(v) = ov.poll_timeout_ms {
            self.ui.poll_timeout_ms = v;
        }
        if let Some(v) = ov.sse_enabled {
            self.ui.sse_enabled = v;
        }
        if let Some(v) = ov.sse_heartbeat_ms {
            self.ui.sse_heartbeat_ms = v;
        }
    }

    /// Normalizes namespace lists and validates all configuration invariants.
    pub fn validate(&self) -> Result<(), AppError> {
        if self.server.port == 0 {
            return Err(AppError::Config(
                "server.port must be greater than 0".to_owned(),
            ));
        }
        if self.server.host.trim().is_empty() {
            return Err(AppError::Config("server.host must not be empty".to_owned()));
        }
        if self.tailscale.load_balancer_class.trim().is_empty() {
            return Err(AppError::Config(
                "tailscale.load_balancer_class must not be empty".to_owned(),
            ));
        }
        if self.tailscale.previous_type_annotation.trim().is_empty()
            || self
                .tailscale
                .previous_node_ports_annotation
                .trim()
                .is_empty()
        {
            return Err(AppError::Config(
                "tailscale annotation keys must not be empty".to_owned(),
            ));
        }
        if self.tailscale.previous_type_annotation == self.tailscale.previous_node_ports_annotation
        {
            return Err(AppError::Config(
                "tailscale.previous_type_annotation and previous_node_ports_annotation must be distinct".to_owned(),
            ));
        }
        if self.ui.poll_interval_ms < 250 {
            return Err(AppError::Config(
                "ui.poll_interval_ms must be at least 250ms".to_owned(),
            ));
        }
        if self.ui.poll_timeout_ms < self.ui.poll_interval_ms {
            return Err(AppError::Config(
                "ui.poll_timeout_ms must be greater than or equal to ui.poll_interval_ms"
                    .to_owned(),
            ));
        }
        if self.ui.sse_heartbeat_ms < 1000 {
            return Err(AppError::Config(
                "ui.sse_heartbeat_ms must be at least 1000ms".to_owned(),
            ));
        }

        validate_namespace_list("kubernetes.namespaces", &self.kubernetes.namespaces)?;
        validate_namespace_list(
            "kubernetes.exclude_namespaces",
            &self.kubernetes.exclude_namespaces,
        )?;
        Ok(())
    }

    fn normalize_and_validate(&mut self) -> Result<(), AppError> {
        self.kubernetes.namespaces = clean_list(&self.kubernetes.namespaces);
        self.kubernetes.exclude_namespaces = clean_list(&self.kubernetes.exclude_namespaces);
        self.validate()
    }
}

fn clean_list(items: &[String]) -> Vec<String> {
    items
        .iter()
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

fn validate_namespace_list(field: &str, items: &[String]) -> Result<(), AppError> {
    for ns in items {
        if !is_valid_dns_1123_label(ns) {
            return Err(AppError::Config(format!(
                "{field} contains invalid DNS-1123 namespace '{ns}'"
            )));
        }
    }
    Ok(())
}

fn non_empty_env(env_vars: &HashMap<String, String>, key: &str) -> Option<String> {
    env_vars
        .get(key)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_u16(key: &str, raw: &str) -> Result<u16, AppError> {
    raw.parse::<u16>()
        .map_err(|err| AppError::Config(format!("invalid {key}='{raw}': {err}")))
}

fn parse_u64(key: &str, raw: &str) -> Result<u64, AppError> {
    raw.parse::<u64>()
        .map_err(|err| AppError::Config(format!("invalid {key}='{raw}': {err}")))
}

fn parse_bool(key: &str, raw: &str) -> Result<bool, AppError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        other => Err(AppError::Config(format!(
            "invalid {key}='{other}': expected boolean"
        ))),
    }
}
