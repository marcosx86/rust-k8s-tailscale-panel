# `rust-k8s-tailscale-panel` — Canonical Specification (`SPEC.md`)

> **Status:** Drafted & Approved Architecture (Incremental Spec-Driven Roadmap)
> **Repository:** `rust-k8s-tailscale-panel`
> **Language & Edition:** Rust (`edition = "2024"`)

---

## 1. Overview & Goals

`rust-k8s-tailscale-panel` is a lightweight, single-binary Kubernetes control panel written in Rust (`axum` + `kube` + `k8s-openapi` + `utoipa`). It provides a focused REST API and an embedded web UI to:

1. **Discover and list all Kubernetes `v1/Service` resources visible to the application** under its active RBAC permissions.
2. **Expose or unexpose each eligible Service via Tailscale** using a single switch control that sets `spec.type = "LoadBalancer"` and `spec.loadBalancerClass = "tailscale"`, and cleanly reverts back to the previous Service type when switched off.
3. **Poll and display the external Tailscale LoadBalancer URL(s)** (`status.loadBalancer.ingress`) once reconciled by `tailscale-operator`, with direct links and copy-to-clipboard support.

---

## 2. Architectural Decisions & Non-Negotiables

1. **Single Self-Contained Repository & Binary:**
   - The `axum` HTTP server embeds static UI assets (`index.html`, `styles.css`, `app.js`) directly into the compiled binary via `include_str!` (zero Node.js runtime or separate frontend build required).
   - Serves the Web UI, REST JSON API, OpenAPI 3.1 schema, and Kubernetes health probes (`/healthz`, `/readyz`) from one process.
2. **RBAC-Aware Service Discovery (Cluster-First with Automatic `403` Fallback):**
   - On discovery, the panel first attempts a cluster-wide `Service` list (`GET /api/v1/services` across all namespaces).
   - If the Kubernetes API returns `403 Forbidden`, it automatically falls back to listing each namespace in `kubernetes.namespaces`, or—when empty—the active pod namespace (`/var/run/secrets/kubernetes.io/serviceaccount/namespace`), `POD_NAMESPACE`, kubeconfig default namespace, or `"default"`.
   - The active `discovery_scope` (`cluster` or `namespaced`) and resolved namespaces are surfaced to the API and UI.
3. **Lossless Toggle-OFF Reversion & Strict Mutation Guardrails:**
   - **Enabling Tailscale (`enabled: true`):** Records `spec.type` in `tailscale-panel.io/previous-type` (and explicit `NodePort` port mappings in `tailscale-panel.io/previous-node-ports` if `NodePort`), then patches `spec.type = "LoadBalancer"` and `spec.loadBalancerClass = "tailscale"`.
   - **Disabling Tailscale (`enabled: false`):** Restores `spec.type` from `tailscale-panel.io/previous-type` (defaulting to `"ClusterIP"`), clears `spec.loadBalancerClass`, restores explicit `nodePort` values if reverting to `NodePort` or clears auto-allocated `spec.ports[*].nodePort` and `spec.healthCheckNodePort` when reverting to `ClusterIP`, and removes the panel's annotations.
   - **Guardrails:** Services that are unsafe or owned by another controller are marked `can_toggle = false` with an explicit `guard_reason` and rejected with `409 Conflict` if mutated:
     - `default/kubernetes` (`kubernetes_system_service`)
     - `ExternalName` or portless headless services (`unsupported_service_type`)
     - `tailscale-operator` proxy services labeled `tailscale.com/managed=true` (`tailscale_managed_proxy`)
     - Existing `LoadBalancer` services with a non-empty `spec.loadBalancerClass` != `"tailscale"` (`foreign_load_balancer`)
4. **Testable Repository Abstraction:**
   - All Kubernetes interactions flow through an async `ServiceRepository` trait, allowing deterministic in-memory mock tests for every discovery, fallback, mutation, guardrail, and sync scenario without requiring a live cluster.
5. **Least-Privilege Security & Secret Hygiene:**
   - RBAC manifests grant permissions **only** on core `services` (`get`, `list`, `watch`, `patch`, `update`)—never `secrets`, `pods`, or cluster-admin roles.
   - Logs never emit kubeconfig contents, bearer tokens, client certificates, or private keys.
   - Container image runs non-root, read-only root filesystem, with all Linux capabilities dropped.

---

## 3. Target Repository Layout

```text
rust-k8s-tailscale-panel/
├── GEMINI.md
├── SPEC.md
├── Cargo.toml
├── Cargo.lock
├── Dockerfile
├── .gitignore
├── .env.example
├── config.example.toml
├── openapi/
│   └── openapi.json
├── assets/
│   ├── index.html
│   ├── styles.css
│   └── app.js
├── deploy/
│   └── kubernetes/
│       ├── base/
│       │   ├── kustomization.yaml
│       │   ├── serviceaccount.yaml
│       │   ├── deployment.yaml
│       │   └── service.yaml
│       └── rbac/
│           ├── cluster-wide/
│           │   ├── kustomization.yaml
│           │   ├── clusterrole.yaml
│           │   └── clusterrolebinding.yaml
│           └── namespaced/
│               ├── kustomization.yaml
│               ├── role.yaml
│               └── rolebinding.yaml
├── specs/
│   ├── 00-architecture-and-config.md
│   ├── 01-kubernetes-discovery-and-rbac.md
│   ├── 02-tailscale-toggle-and-sync.md
│   ├── 03-rest-api-and-openapi.md
│   ├── 04-embedded-web-ui.md
│   ├── 05-kubernetes-deployment-and-packaging.md
│   ├── 06-service-hostname-and-proxy-annotations.md
│   ├── 07-realtime-watch-and-sse.md
│   ├── 08-ingress-and-funnel.md
│   ├── 09-operator-crd-discovery.md
│   └── 10-deactivation-confirmation-dialog.md
├── src/
│   ├── main.rs
│   ├── lib.rs
│   ├── config.rs
│   ├── telemetry.rs
│   ├── error.rs
│   ├── domain/
│   │   ├── mod.rs
│   │   ├── service.rs
│   │   └── tailscale.rs
│   ├── k8s/
│   │   ├── mod.rs
│   │   ├── client.rs
│   │   └── repository.rs
│   ├── api/
│   │   ├── mod.rs
│   │   ├── health.rs
│   │   ├── services.rs
│   │   └── openapi.rs
│   └── ui/
│       └── mod.rs
└── tests/
    ├── config_and_health.rs
    ├── k8s_discovery_fallback.rs
    ├── tailscale_toggle_and_sync.rs
    ├── rest_api_and_openapi.rs
    ├── embedded_ui.rs
    └── k8s_manifests.rs
```

---

## 4. Incremental Spec Roadmap (One Spec Per Commit)

Each module below defines a self-contained vertical milestone implemented strictly in order:

| Order | Spec File | Scope & Deliverable | Commit Message Prefix |
| :--- | :--- | :--- | :--- |
| **00** | [`specs/00-architecture-and-config.md`](specs/00-architecture-and-config.md) | Rust crate scaffold, layered config (`defaults` -> `config.toml` -> `.env`/env -> overrides), `tracing` setup, `AppError`, `/healthz` & `/readyz` | `feat(config): ...` |
| **01** | [`specs/01-kubernetes-discovery-and-rbac.md`](specs/01-kubernetes-discovery-and-rbac.md) | `kube` client modes, `ServiceRepository` trait, cluster-wide list with `403` fallback, service mapping & guardrails | `feat(k8s): ...` |
| **02** | [`specs/02-tailscale-toggle-and-sync.md`](specs/02-tailscale-toggle-and-sync.md) | Toggle ON/OFF state machine, annotation preservation, `nodePort` cleanup, `sync_state` & external URL synthesis | `feat(tailscale): ...` |
| **03** | [`specs/03-rest-api-and-openapi.md`](specs/03-rest-api-and-openapi.md) | REST endpoints (`/api/v1/config`, `/api/v1/services`, `PATCH .../tailscale`), DNS-1123 validation, OpenAPI 3.1 export | `feat(api): ...` |
| **04** | [`specs/04-embedded-web-ui.md`](specs/04-embedded-web-ui.md) | Embedded responsive HTML/CSS/JS UI, Tailscale toggle switch, live polling for external URLs & copy actions (`v0.1` Done) | `feat(ui): ...` |
| **05** | [`specs/05-kubernetes-deployment-and-packaging.md`](specs/05-kubernetes-deployment-and-packaging.md) | Non-root `Dockerfile`, Kustomize base + cluster/namespaced RBAC overlays, manifest & security tests (`v0.1` Done) | `feat(deploy): ...` |
| **06** | [`specs/06-service-hostname-and-proxy-annotations.md`](specs/06-service-hostname-and-proxy-annotations.md) | Custom MagicDNS hostname & `ProxyGroup` / `ProxyClass` Service annotations (`v0.2` Done — see [`ROADMAP.md`](ROADMAP.md)) | `feat(tailscale): ...` |
| **07** | [`specs/07-realtime-watch-and-sse.md`](specs/07-realtime-watch-and-sse.md) | Background `kube::runtime::watcher` & `GET /api/v1/events` SSE live updates with polling fallback (`v0.2` Done) | `feat(api): ...` |
| **08** | [`specs/08-ingress-and-funnel.md`](specs/08-ingress-and-funnel.md) | Layer 7 `Ingress` inspection & Tailscale Funnel toggle with public-exposure confirmation (`v0.2` Done) | `feat(ingress): ...` |
| **09** | [`specs/09-operator-crd-discovery.md`](specs/09-operator-crd-discovery.md) | Read-only `ProxyGroup`, `ProxyClass`, & `Connector` CRD discovery with graceful `403`/`404` fallback (`v0.2` Done) | `feat(k8s): ...` |
| **10** | [`specs/10-deactivation-confirmation-dialog.md`](specs/10-deactivation-confirmation-dialog.md) | Confirmation popup `<dialog>` when deactivating Service Tailscale LoadBalancer or Ingress Funnel in the Web UI | `feat(ui): ...` |

---

## 5. Toolchain & Verification Gate

Before any implementation commit is created (starting with Spec `00`):

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

> **Windows Note:** If `cargo` is not on the default shell `PATH`, invoke `%USERPROFILE%\.cargo\bin\cargo.exe` or prepend `%USERPROFILE%\.cargo\bin` to `PATH`.
