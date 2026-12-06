# `rust-k8s-tailscale-panel`

A lightweight, single-binary Rust control panel for Kubernetes that lists every `v1/Service` visible to the application, lets you expose or unexpose Services via `tailscale-operator` with a single toggle switch, and polls for the resulting Tailscale MagicDNS external URLs.

---

## Features

- **RBAC-Aware Service Discovery:** Attempts cluster-wide `v1/Service` listing first and automatically falls back on `403 Forbidden` to configured namespaces (`TS_PANEL__KUBERNETES__NAMESPACES`) or the active pod/kubeconfig namespace.
- **One-Switch Tailscale LoadBalancer Toggle:** Sets `spec.type = "LoadBalancer"` and `spec.loadBalancerClass = "tailscale"`, while saving `tailscale-panel.io/previous-type` (and `tailscale-panel.io/previous-node-ports` for `NodePort` Services) so toggling OFF restores the original Service cleanly.
- **Safety Guardrails:** Protects `default/kubernetes`, `ExternalName` Services, portless headless Services, `tailscale-operator` internal proxies (`tailscale.com/managed=true`), and foreign `LoadBalancer` Services from accidental mutation.
- **Live External URL Polling & Copy:** Polls `GET /api/v1/services/{namespace}/{name}` until `tailscale-operator` populates `status.loadBalancer.ingress`, then renders clickable MagicDNS HTTP/HTTPS links with one-click copy.
- **Self-Contained Binary & Hardened UI:** `axum` serves the REST API, OpenAPI 3.1 spec, `/healthz` + `/readyz` probes, and embedded HTML/CSS/JS assets with strict Content Security Policy headers (zero Node.js runtime required).
- **Least-Privilege Deployment:** Non-root distroless `Dockerfile` and Kustomize overlays (`cluster-wide` and `namespaced`) granting RBAC permissions exclusively to core `services`.

---

## Quick Start

### Run Locally Against Your Current Kubeconfig

```powershell
# Optional: copy and customize configuration
cp .env.example .env
cp config.example.toml config.toml

# Run the server (defaults to http://0.0.0.0:8080)
cargo run --locked
```

Open [http://localhost:8080](http://localhost:8080) in your browser.

### Build Container Image

```powershell
docker build -t rust-k8s-tailscale-panel:0.1.0 .
```

### Deploy to Kubernetes with Kustomize

Choose either the cluster-wide RBAC overlay or the single-namespace RBAC overlay:

```powershell
# Cluster-wide Service discovery (ClusterRole)
kubectl apply -k deploy/kubernetes/rbac/cluster-wide

# Single-namespace Service discovery (Role)
kubectl apply -k deploy/kubernetes/rbac/namespaced
```

---

## Configuration

Configuration loads in 4-tier precedence (lowest to highest):
1. Compiled defaults
2. `config.toml` (or path in `TS_PANEL_CONFIG`)
3. `.env` / environment variables prefixed with `TS_PANEL__`
4. Programmatic overrides

See [`.env.example`](.env.example) and [`config.example.toml`](config.example.toml) for all keys (`TS_PANEL__SERVER__PORT`, `TS_PANEL__KUBERNETES__MODE`, `TS_PANEL__KUBERNETES__NAMESPACES`, `TS_PANEL__KUBERNETES__EXCLUDE_NAMESPACES`, `TS_PANEL__TAILSCALE__LOAD_BALANCER_CLASS`, `TS_PANEL__UI__POLL_INTERVAL_MS`, etc.).

---

## HTTP & REST API

| Method | Path | Description |
| :--- | :--- | :--- |
| `GET` | `/` | Embedded Web UI dashboard |
| `GET` | `/healthz` | Liveness probe |
| `GET` | `/readyz` | Kubernetes readiness probe |
| `GET` | `/api/v1/config` | Public Tailscale & UI polling configuration |
| `GET` | `/api/v1/services` | List visible Services (`?namespace=`, `?search=`, `?tailscale_only=`) |
| `GET` | `/api/v1/services/{namespace}/{name}` | Fetch single Service summary & sync status |
| `PATCH` | `/api/v1/services/{namespace}/{name}/tailscale` | Toggle Tailscale `LoadBalancer` (`{"enabled": true\|false}`) |
| `GET` | `/api/v1/openapi.json` | Live OpenAPI 3.1 JSON specification |

---

## Development & Verification

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

# Re-export OpenAPI 3.1 snapshot after API changes
cargo run -- --export-openapi
```

---

## Specification & Roadmap

This project uses strict spec-driven development:
- [`SPEC.md`](SPEC.md) — Canonical master architecture & invariants
- [`ROADMAP.md`](ROADMAP.md) — Completed `v0.1` specs (`00`–`05`) and planned `v0.2` Tailscale Operator features (`06`–`09`: custom hostnames, `ProxyGroup`/`ProxyClass`, SSE live watch, Layer 7 Ingress & Funnel, and Operator CRD discovery)
- [`openapi/openapi.json`](openapi/openapi.json) — Committed OpenAPI 3.1 contract
