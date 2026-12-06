# Spec 09 — Tailscale Operator CRD Discovery (`ProxyGroup`, `ProxyClass`, `Connector`)

> **Depends on:** [`specs/06-service-hostname-and-proxy-annotations.md`](06-service-hostname-and-proxy-annotations.md)
> **RBAC Impact:** Opt-in read-only (`get`, `list`, `watch`) on `tailscale.com` CRDs (`proxygroups`, `proxyclasses`, `connectors`); degrades gracefully on `403` / `404`
> **Commit Scope:** `feat(k8s)` / `feat(api)` / `feat(ui)` / `feat(deploy)`

---

## 1. Purpose

Discover cluster-scoped Tailscale Operator custom resources (`tailscale.com/v1alpha1`) so the panel can:
1. Auto-populate **ProxyGroup** and **ProxyClass** selectors when configuring Service annotations (Spec `06`).
2. Provide a read-only **Connectors** status view showing Subnet Routers, Exit Nodes, and App Connectors configured in the cluster.

---

## 2. Dynamic CRD Discovery & Graceful Degradation (`src/k8s/crd_repository.rs`)

- Query `tailscale.com/v1alpha1` resources dynamically using `kube::api::DynamicObject` + `ApiResource`:
  - `ProxyGroup` (`proxygroups`, cluster-scoped)
  - `ProxyClass` (`proxyclasses`, cluster-scoped)
  - `Connector` (`connectors`, cluster-scoped)
- **Graceful Degradation:**
  - If the cluster returns `404 Not Found` (operator CRDs not installed) or `403 Forbidden` (RBAC not granted), mark `capabilities.crds = false` (or per-CRD availability flags) and return empty lists without erroring `/readyz` or blocking Services management.

---

## 3. Domain Summaries & REST Endpoints

### 3.1 Summaries
- `ProxyGroupSummary`: `name`, `group_type` (`ingress` | `egress` | `kube-apiserver` | unknown), `replicas`, `ready_replicas`, `status_ready: bool`.
- `ProxyClassSummary`: `name`, `ready: bool`, `metrics_enabled: bool`, `status_message: Option<String>`.
- `ConnectorSummary`: `name`, `hostname: Option<String>`, `subnet_routes: Vec<String>`, `is_exit_node: bool`, `app_connector_routes: Vec<String>`, `tailnet_ips: Vec<String>`, `ready: bool`.

### 3.2 Endpoints (`src/api/crds.rs` & OpenAPI)
| Method | Path | Purpose | Status Codes |
| :--- | :--- | :--- | :--- |
| `GET` | `/api/v1/tailscale/proxy-groups` | List discovered `ProxyGroup` resources | `200`, `502` |
| `GET` | `/api/v1/tailscale/proxy-classes` | List discovered `ProxyClass` resources | `200`, `502` |
| `GET` | `/api/v1/tailscale/connectors` | List discovered `Connector` resources | `200`, `502` |

Each response includes `{ "available": true|false, "items": [...] }` so callers distinguish "0 resources exist" from "CRD not installed or RBAC denied".

---

## 4. Embedded UI & Opt-In RBAC Manifests

- **UI (`assets/`):**
  - When `proxy-groups` / `proxy-classes` are `available: true`, enhance the Spec `06` annotation inputs with `<datalist>` / dropdown suggestions showing readiness status.
  - Add a read-only **Connectors** tab (visible when `connectors.available === true`) displaying each Connector's role (Subnet Router / Exit Node / App Connector), advertised CIDRs, Tailnet IPs, and Ready condition.
- **RBAC (`deploy/kubernetes/rbac/extended-crds/`):**
  - Opt-in `ClusterRole` granting read-only `verbs: ["get", "list", "watch"]` on `apiGroups: ["tailscale.com"]`, `resources: ["proxygroups", "proxyclasses", "connectors"]`.

---

## 5. Test Matrix (`tests/operator_crds.rs`)

1. **Dynamic CRD Parsing:** Parses realistic `ProxyGroup`, `ProxyClass`, and `Connector` `DynamicObject` fixtures into typed summaries.
2. **Graceful `403` / `404` Degradation:** Returns `available: false, items: []` with `200 OK` instead of failing API requests when CRDs are absent or forbidden.
3. **Least-Privilege Manifest Check:** Verify `extended-crds` `ClusterRole` grants **only** read-only verbs (`get`, `list`, `watch`) on `tailscale.com` resources (`proxygroups`, `proxyclasses`, `connectors`) — no write/delete verbs.
