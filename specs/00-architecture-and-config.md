# Spec 00 — Architecture, Crate Bootstrap, Config & Telemetry

> **Depends on:** [`SPEC.md`](../SPEC.md)
> **Commit Scope:** `feat(config)` / `feat(telemetry)`

---

## 1. Purpose

Establish the compilable Rust crate (`edition = "2024"`), layered configuration loader, structured `tracing` telemetry, typed `AppError` hierarchy, HTTP server lifecycle, and Kubernetes health probe endpoints (`/healthz`, `/readyz`).

---

## 2. Crate & Dependency Baseline

### `Cargo.toml` Metadata
- `name = "rust-k8s-tailscale-panel"`
- `version = "0.1.0"`
- `edition = "2024"`
- `rust-version = "1.85"`

### Core Dependencies
- **Async Runtime & HTTP:** `tokio` (`macros`, `rt-multi-thread`, `signal`), `axum`, `tower-http` (`trace`, `set-header`)
- **Kubernetes Client:** `kube` (`client`, `config`, `runtime`, `rustls-tls`), `k8s-openapi` (`latest` or `v1_32` feature matching cluster support)
- **Serialization & Config:** `serde` (`derive`), `serde_json`, `toml`, `dotenvy`, `config` (or explicit layered loader over `toml` + `std::env` for deterministic precedence)
- **OpenAPI & Errors:** `utoipa` (`axum_extras`), `thiserror`, `anyhow`
- **Telemetry:** `tracing`, `tracing-subscriber` (`env-filter`, `fmt`, `json`)
- **Dev Dependencies:** `tower` (`util`), `http-body-util`, `serde_yaml` (for Spec 05 manifest validation), `tempfile`

---

## 3. Configuration Schema & 4-Tier Precedence

### Precedence Order (Lowest -> Highest)
1. **Compiled Defaults** (`AppConfig::default()`)
2. **TOML File** (`config.toml` in CWD, or path specified via `TS_PANEL_CONFIG`)
3. **Environment Variables** (`.env` loaded first if present via `dotenvy::dotenv().ok()`, then process environment variables prefixed with `TS_PANEL__` using `__` as section separator)
4. **Programmatic Overrides** (`AppConfig::from_overrides(...)` used in tests and CLI wiring)

### `AppConfig` Structure

```rust
pub struct AppConfig {
    pub server: ServerConfig,
    pub log: LogConfig,
    pub kubernetes: KubernetesConfig,
    pub tailscale: TailscaleConfig,
    pub ui: UiConfig,
}
```

| Section | Field | Type | Default | Env Var |
| :--- | :--- | :--- | :--- | :--- |
| `server` | `host` | `String` | `"0.0.0.0"` | `TS_PANEL__SERVER__HOST` |
| `server` | `port` | `u16` | `8080` | `TS_PANEL__SERVER__PORT` |
| `log` | `level` | `String` | `"info"` | `TS_PANEL__LOG__LEVEL` |
| `log` | `format` | `LogFormat` (`pretty` \| `json`) | `pretty` | `TS_PANEL__LOG__FORMAT` |
| `kubernetes` | `mode` | `K8sMode` (`auto` \| `in_cluster` \| `kubeconfig`) | `auto` | `TS_PANEL__KUBERNETES__MODE` |
| `kubernetes` | `kubeconfig_path` | `Option<PathBuf>` | `None` | `TS_PANEL__KUBERNETES__KUBECONFIG_PATH` |
| `kubernetes` | `context` | `Option<String>` | `None` | `TS_PANEL__KUBERNETES__CONTEXT` |
| `kubernetes` | `namespaces` | `Vec<String>` (comma-separated in env) | `[]` | `TS_PANEL__KUBERNETES__NAMESPACES` |
| `kubernetes` | `exclude_namespaces` | `Vec<String>` (comma-separated in env) | `[]` | `TS_PANEL__KUBERNETES__EXCLUDE_NAMESPACES` |
| `kubernetes` | `pod_namespace_path` | `PathBuf` | `"/var/run/secrets/kubernetes.io/serviceaccount/namespace"` | `TS_PANEL__KUBERNETES__POD_NAMESPACE_PATH` |
| `tailscale` | `load_balancer_class` | `String` | `"tailscale"` | `TS_PANEL__TAILSCALE__LOAD_BALANCER_CLASS` |
| `tailscale` | `previous_type_annotation` | `String` | `"tailscale-panel.io/previous-type"` | `TS_PANEL__TAILSCALE__PREVIOUS_TYPE_ANNOTATION` |
| `tailscale` | `previous_node_ports_annotation` | `String` | `"tailscale-panel.io/previous-node-ports"` | `TS_PANEL__TAILSCALE__PREVIOUS_NODE_PORTS_ANNOTATION` |
| `ui` | `poll_interval_ms` | `u64` | `2000` | `TS_PANEL__UI__POLL_INTERVAL_MS` |
| `ui` | `poll_timeout_ms` | `u64` | `120000` | `TS_PANEL__UI__POLL_TIMEOUT_MS` |

### Validation Rules
- `server.port > 0`
- `tailscale.load_balancer_class` non-empty
- `tailscale.previous_type_annotation` and `previous_node_ports_annotation` non-empty and distinct
- `ui.poll_interval_ms >= 250` and `ui.poll_timeout_ms >= ui.poll_interval_ms`
- `kubernetes.namespaces` and `exclude_namespaces` entries trimmed; empty segments dropped; invalid DNS-1123 labels fail config validation at startup.

---

## 4. Telemetry & Secret Redaction

- Initialize `tracing_subscriber` using `EnvFilter` defaulting to `log.level` (`RUST_LOG` overrides if set).
- Support `pretty` (human-readable local dev) and `json` (structured Kubernetes log aggregation) formats.
- **Redaction Rule:** Startup diagnostics may log `server.host:port`, `kubernetes.mode`, `kubernetes.context`, `kubernetes.namespaces`, and `tailscale.load_balancer_class`, but MUST NEVER log kubeconfig file contents, bearer tokens, TLS keys, or raw `Authorization` headers.

---

## 5. Health Probes & Graceful Shutdown

- `GET /healthz`:
  - Returns `200 OK` with `{"status": "ok"}` whenever the Axum process is alive.
- `GET /readyz`:
  - Checks whether the application state has an initialized Kubernetes connectivity probe (or mock repository in test mode).
  - Returns `200 OK` with `{"status": "ready", "discovery_scope": "..."}` when ready, or `503 Service Unavailable` with `{"status": "not_ready", "reason": "..."}` if Kubernetes client initialization/connectivity failed.
- HTTP server handles `SIGINT` / `SIGTERM` gracefully via `axum::serve(...).with_graceful_shutdown(...)`.

---

## 6. Test Matrix (`tests/config_and_health.rs`)

1. **Defaults Verification:** `AppConfig::default()` matches every documented default value.
2. **4-Tier Precedence:** Verify `defaults` < `config.toml` < `TS_PANEL__*` env vars < programmatic overrides, including comma-separated `TS_PANEL__KUBERNETES__NAMESPACES=apps,media`.
3. **Config Validation Rejections:** Invalid `port = 0`, `poll_interval_ms = 100`, `poll_timeout_ms < poll_interval_ms`, or invalid namespace name returns descriptive `ConfigError`.
4. **Probe Contracts:** `GET /healthz` returns `200 OK` JSON; `GET /readyz` returns `200 OK` when ready and `503 Service Unavailable` when readiness state is unready.
