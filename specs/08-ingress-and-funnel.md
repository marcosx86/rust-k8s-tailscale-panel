# Spec 08 — Layer 7 HTTPS Ingress & Tailscale Funnel Management

> **Depends on:** [`specs/04-embedded-web-ui.md`](04-embedded-web-ui.md)
> **RBAC Impact:** Opt-in `networking.k8s.io` `ingresses` (`get`, `list`, `watch`, `patch`, `update`); degrades gracefully on `403 Forbidden`
> **Commit Scope:** `feat(ingress)` / `feat(api)` / `feat(ui)` / `feat(deploy)`

---

## 1. Purpose

Extend the panel beyond Layer 3/4 `Service` LoadBalancers to inspect Tailscale Layer 7 HTTPS `Ingress` resources (`spec.ingressClassName == "tailscale"`) and toggle **Tailscale Funnel** (`tailscale.com/funnel: "true"`), which exposes the Ingress to the public internet with a mandatory confirmation safety gate.

---

## 2. Capability Detection & Graceful `403` Degradation

- Add `IngressRepository` trait (`src/k8s/ingress_repository.rs`) with `list_ingresses`, `get_ingress`, and `set_funnel_enabled`, using the same cluster-first + `403` namespace fallback pattern as `ServiceRepository`.
- Add `GET /api/v1/capabilities` (or embed `capabilities: { ingress: bool, crds: bool }` in `GET /api/v1/config` / `GET /api/v1/services`):
  - If listing `networking.k8s.io/v1` `Ingress` returns `403 Forbidden` across all scopes, report `capabilities.ingress = false` and hide/disable the **Ingresses** tab in the UI with an informational note (never failing `/readyz` or blocking the core `Services` tab).

---

## 3. Domain Model (`IngressSummary`)

```rust
pub struct IngressSummary {
    pub namespace: String,
    pub name: String,
    pub ingress_class_name: Option<String>,
    pub tailscale_managed: bool,         // ingressClassName == config.tailscale.load_balancer_class
    pub funnel_enabled: bool,            // metadata.annotations["tailscale.com/funnel"] == "true"
    pub can_toggle_funnel: bool,         // true iff tailscale_managed
    pub tls_hosts: Vec<String>,
    pub external_urls: Vec<String>,      // https://{hostname} from status.loadBalancer.ingress
    pub sync_state: SyncState,           // Disabled | Pending | Ready | Conflict
}
```

---

## 4. REST API Endpoints (`src/api/ingresses.rs` & OpenAPI)

| Method | Path | Purpose | Status Codes |
| :--- | :--- | :--- | :--- |
| `GET` | `/api/v1/ingresses` | List visible `networking.k8s.io/v1` Ingresses (filtered to Tailscale class by default, `?all=true` optional) | `200`, `403`, `502` |
| `GET` | `/api/v1/ingresses/{namespace}/{name}` | Fetch single `IngressSummary` | `200`, `400`, `403`, `404`, `502` |
| `PATCH` | `/api/v1/ingresses/{namespace}/{name}/funnel` | Toggle `tailscale.com/funnel` annotation | `200`, `400`, `403`, `404`, `409`, `502` |

### Public-Exposure Safety Guard (`PATCH .../funnel`)
Request body:
```json
{
  "enabled": true,
  "confirm_public_exposure": true
}
```
- Enabling Funnel (`enabled: true`) **MUST** require `confirm_public_exposure: true`; otherwise reject with `400 Bad Request` (`error.code = "confirmation_required"`).
- Toggling Funnel on an Ingress whose `spec.ingressClassName != "tailscale"` returns `409 Conflict` (`guardrail_blocked`).
- Disabling Funnel (`enabled: false`) removes the `tailscale.com/funnel` annotation cleanly.

---

## 5. Embedded UI & Opt-In RBAC Manifests

- **UI (`assets/`):**
  - Add top navigation tabs: **Services** | **Ingresses** (shown when `capabilities.ingress === true`).
  - **Ingresses** view displays hostnames, TLS/HTTPS MagicDNS URLs, and a **Public Funnel** switch button.
  - Switching Funnel ON opens an accessible confirmation dialog warning: *"Enabling Tailscale Funnel exposes this Ingress to the public internet."* before sending `confirm_public_exposure: true`.
- **RBAC (`deploy/kubernetes/rbac/`):**
  - Add an opt-in Kustomize component/overlay (`deploy/kubernetes/rbac/extended-ingress/`) granting `apiGroups: ["networking.k8s.io"]`, `resources: ["ingresses"]`, `verbs: ["get", "list", "watch", "patch", "update"]`. Default base overlays remain strictly `services`-only.

---

## 6. Test Matrix (`tests/ingress_and_funnel.rs`)

1. **Cluster-First & `403` Graceful Degradation:** `403` on Ingress discovery sets `capabilities.ingress = false` without degrading `/readyz` or `/api/v1/services`.
2. **Funnel Toggle Requires Confirmation:** `PATCH .../funnel` with `enabled: true, confirm_public_exposure: false` returns `400 confirmation_required`.
3. **Funnel Toggle ON/OFF Lifecycle:** Sets `tailscale.com/funnel: "true"` and cleanly removes the annotation on disable.
4. **Non-Tailscale Ingress Guardrail:** `PATCH .../funnel` on `ingressClassName: "nginx"` returns `409 guardrail_blocked`.
5. **Manifest Least-Privilege Check:** Extended overlay grants only `networking.k8s.io/ingresses` in addition to core `services`.
