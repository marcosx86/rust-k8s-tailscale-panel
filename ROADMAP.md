# `rust-k8s-tailscale-panel` Roadmap

This roadmap tracks the completed `v0.1` foundation, the planned `v0.2` Tailscale Kubernetes Operator feature specs (`06`–`09`), and future backlog candidates. All roadmap items follow the repository's spec-driven workflow (`SPEC.md` -> `specs/*.md` -> implementation -> tests).

---

## Completed (`v0.1` — Core Service Exposure Panel)

| Spec | Milestone | Status |
| :--- | :--- | :--- |
| [`specs/00-architecture-and-config.md`](specs/00-architecture-and-config.md) | Crate scaffold, 4-tier config precedence, structured `tracing` telemetry, `/healthz` & `/readyz` probes | Done (`94e281b`) |
| [`specs/01-kubernetes-discovery-and-rbac.md`](specs/01-kubernetes-discovery-and-rbac.md) | `kube` client modes, `ServiceRepository` abstraction, cluster-first `403` namespace fallback, guardrails | Done (`2f78fa9`) |
| [`specs/02-tailscale-toggle-and-sync.md`](specs/02-tailscale-toggle-and-sync.md) | Lossless ON/OFF `LoadBalancer` toggle state machine, `nodePort` cleanup, `sync_state` & URL synthesis | Done (`d38cd67`) |
| [`specs/03-rest-api-and-openapi.md`](specs/03-rest-api-and-openapi.md) | REST JSON API (`/api/v1/*`), DNS-1123 path validation, OpenAPI 3.1 export (`openapi/openapi.json`) | Done (`1e03b3b`) |
| [`specs/04-embedded-web-ui.md`](specs/04-embedded-web-ui.md) | Embedded CSP-hardened HTML/CSS/JS dashboard, accessible switch toggle, live polling & copyable URLs | Done (`4f62e8e`) |
| [`specs/05-kubernetes-deployment-and-packaging.md`](specs/05-kubernetes-deployment-and-packaging.md) | Non-root distroless `Dockerfile`, Kustomize base, cluster-wide & namespaced least-privilege RBAC overlays | Done (`ca9245f`) |

---

## Planned (`v0.2` — Tailscale Operator Integration & Real-Time Updates)

| Spec | Feature | RBAC Impact | Status |
| :--- | :--- | :--- | :--- |
| [`specs/06-service-hostname-and-proxy-annotations.md`](specs/06-service-hostname-and-proxy-annotations.md) | **Custom MagicDNS Hostname & HA `ProxyGroup` / `ProxyClass` Annotations** — Inline per-Service editor for `tailscale.com/hostname`, `tailscale.com/proxy-group`, and `tailscale.com/proxy-class` | **Zero extra RBAC** (`services` only) | Done |
| [`specs/07-realtime-watch-and-sse.md`](specs/07-realtime-watch-and-sse.md) | **Real-Time Watch & Server-Sent Events (`GET /api/v1/events`)** — Background `kube::runtime::watcher` streaming `Service` updates instantly to the UI with automatic polling fallback | **Zero extra RBAC** (uses existing `watch` verb on `services`) | Done |
| [`specs/08-ingress-and-funnel.md`](specs/08-ingress-and-funnel.md) | **Layer 7 HTTPS `Ingress` & Tailscale Funnel Management** — Inspect `ingressClassName: tailscale` Ingresses and toggle public internet exposure (`tailscale.com/funnel: "true"`) behind explicit confirmation | **Opt-in RBAC** (`networking.k8s.io/ingresses`); degrades gracefully on `403` | Done |
| [`specs/09-operator-crd-discovery.md`](specs/09-operator-crd-discovery.md) | **Operator CRD Discovery (`ProxyGroup`, `ProxyClass`, `Connector`)** — Populate `ProxyGroup`/`ProxyClass` dropdowns and display cluster `Connector` status (Subnet Routers, Exit Nodes, App Connectors) | **Opt-in RBAC** (`tailscale.com/*` read-only); degrades gracefully on `403`/`404` | Done |
| [`specs/10-deactivation-confirmation-dialog.md`](specs/10-deactivation-confirmation-dialog.md) | **Deactivation Confirmation Popup** — Modal `<dialog>` confirmation when disabling Service Tailscale LoadBalancer or Ingress Public Funnel in the Web UI | **Zero extra RBAC** (UI-only) | Done |

---

## Future Backlog (Un-specced Candidates)

- **ACL Tags Editor (`tailscale.com/tags`):** Validate and edit comma-separated `tag:*` values directly on Services and Ingresses for fine-grained tailnet ACL targeting.
- **Annotation-Only Exposure Mode (`tailscale.com/expose: "true"`):** Detect Services exposed via annotation without changing `spec.type` (allowing coexistence with existing cloud/MetalLB `LoadBalancer` Services).
- **Egress Service Detection (`tailscale.com/tailnet-fqdn` / `tailscale.com/tailnet-ip`):** Classify Tailscale Egress `ExternalName` Services separately from unsupported `ExternalName` Services and display their target tailnet endpoint.
