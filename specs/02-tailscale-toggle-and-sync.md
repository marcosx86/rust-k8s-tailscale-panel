# Spec 02 — Tailscale Toggle State Machine & Operator Sync Polling

> **Depends on:** [`specs/01-kubernetes-discovery-and-rbac.md`](01-kubernetes-discovery-and-rbac.md)
> **Commit Scope:** `feat(tailscale)`

---

## 1. Purpose

Implement the safe state machine for toggling a Kubernetes `v1/Service` to and from Tailscale `LoadBalancer` mode, preserving the prior Service type cleanly on toggle-off, and computing `tailscale-operator` synchronization state and external URLs for polling.

---

## 2. Domain Model (`ServiceSummary`)

```rust
pub struct ServiceSummary {
    pub namespace: String,
    pub name: String,
    pub uid: Option<String>,
    pub resource_version: Option<String>,
    pub service_type: String,                 // ClusterIP | NodePort | LoadBalancer | ExternalName
    pub cluster_ip: Option<String>,
    pub load_balancer_class: Option<String>,
    pub tailscale_enabled: bool,              // true iff type == "LoadBalancer" && loadBalancerClass == config.class
    pub previous_type: Option<String>,        // from tailscale-panel.io/previous-type
    pub can_toggle: bool,
    pub guard_reason: Option<GuardReason>,
    pub sync_state: SyncState,                // Disabled | Pending | Ready | Conflict
    pub ports: Vec<ServicePortSummary>,
    pub ingress: Vec<IngressEndpoint>,        // status.loadBalancer.ingress entries
    pub external_urls: Vec<ExternalUrl>,      // synthesized clickable URLs
    pub annotations: BTreeMap<String, String>,// tailscale.com/* & tailscale-panel.io/* relevant annotations
}
```

---

## 3. Toggle Mutation State Machine (`src/domain/tailscale.rs`)

### 3.1 Enable Tailscale (`enabled: true`)

1. Fetch current `Service` via `ServiceRepository::get_service(namespace, name)` (returns `404` if missing).
2. Evaluate guardrails (`Spec 01 §4`). If `can_toggle == false`, abort with `409 Conflict` including `guard_reason`.
3. **Idempotency:** If `spec.type == "LoadBalancer"` and `spec.loadBalancerClass == Some(config.load_balancer_class)`, return the current `ServiceSummary` immediately without issuing a write.
4. Determine current `spec.type` (default `"ClusterIP"` if `None`).
5. Prepare annotation updates:
   - Set `metadata.annotations[previous_type_annotation] = current_type`.
   - If `current_type == "NodePort"`, serialize explicit `nodePort` entries from `spec.ports` (as JSON array `[{"port":80,"protocol":"TCP","nodePort":30080}]`) into `metadata.annotations[previous_node_ports_annotation]` (only if any port has `nodePort`).
6. Set:
   - `spec.type = Some("LoadBalancer")`
   - `spec.loadBalancerClass = Some(config.load_balancer_class.clone())`
7. Persist using `metadata.resourceVersion` for optimistic concurrency. If Kubernetes returns `409 Conflict` (concurrent update), re-fetch once and retry if still safe, or surface `409 Conflict` after 1 retry.

### 3.2 Disable Tailscale (`enabled: false`)

1. Fetch current `Service` (`404` if missing).
2. Evaluate guardrails. If `can_toggle == false`, abort with `409 Conflict`.
3. **Idempotency:** If `tailscale_enabled == false`, return current `ServiceSummary` immediately.
4. Determine target reversion type:
   - Read `metadata.annotations[previous_type_annotation]`.
   - Allow only `"ClusterIP"` or `"NodePort"`; default to `"ClusterIP"` if missing or unrecognized.
5. Apply `spec` reversion:
   - `spec.type = Some(target_type)`
   - `spec.loadBalancerClass = None` (explicit `null` in merge patch so Kubernetes clears the field)
   - If `target_type == "ClusterIP"`:
     - Clear `port.nodePort = None` for every entry in `spec.ports` (Kubernetes rejects `ClusterIP` Services with lingering `nodePort` values unless cleared).
     - Clear `spec.healthCheckNodePort = None`.
   - If `target_type == "NodePort"`:
     - If `previous_node_ports_annotation` is present and valid JSON, restore matching `nodePort` values on ports with matching `(port, protocol)`; otherwise leave Kubernetes-allocated `nodePort`s intact.
6. Remove panel annotations (`previous_type_annotation`, `previous_node_ports_annotation` set to `null` in patch / removed in replacement).
7. Persist with optimistic concurrency (`resourceVersion`).

> **Why Merge/Strategic Patch or Replace:**
> Using a clean Kubernetes update/patch payload that explicitly nulls cleared fields (`loadBalancerClass: null`, `nodePort: null`, annotation keys: `null`) ensures `kube-apiserver` removes them cleanly regardless of server-side field ownership.

---

## 4. `tailscale-operator` Sync State & External URL Synthesis

### 4.1 `SyncState` Rules

| Condition | `sync_state` |
| :--- | :--- |
| `guard_reason == Some(ForeignLoadBalancer)` | `Conflict` |
| `tailscale_enabled == false` | `Disabled` |
| `tailscale_enabled == true` AND `status.loadBalancer.ingress` has at least one `hostname` or `ip` | `Ready` |
| `tailscale_enabled == true` AND `status.loadBalancer.ingress` is empty | `Pending` |

### 4.2 `ExternalUrl` Derivation

For each `IngressEndpoint` (`host = ingress.hostname.or(ingress.ip)`):
- If `spec.ports` is non-empty, iterate over ports:
  - Skip non-TCP protocols (`UDP`, `SCTP`) for HTTP/HTTPS URL synthesis (or mark `scheme = "udp"` / `"sctp"` with `clickable = false` so the UI displays `host:port` as non-link metadata).
  - For `TCP` (or omitted protocol, which defaults to `TCP` in K8s):
    - Determine `scheme`:
      - `"https"` if `port == 443`, `port == 8443`, or `port.name` starts with `"https"` / equals `"tls"`.
      - `"http"` otherwise.
    - Omit default port suffix when `(scheme == "https" && port == 443)` or `(scheme == "http" && port == 80)`.
    - Format URL: `"{scheme}://{host}"` or `"{scheme}://{host}:{port}"`.
- If `spec.ports` is empty, emit `https://{host}` as a fallback display entry.
- Deduplicate URLs preserving port order; prefer `hostname` (MagicDNS FQDN, e.g., `my-svc.tailnet-abc.ts.net`) before raw Tailscale IP (`100.x.y.z`).

---

## 5. Test Matrix (`tests/tailscale_toggle_and_sync.rs`)

1. **Toggle ON (`ClusterIP` -> Tailscale `LoadBalancer`):** Records `tailscale-panel.io/previous-type = "ClusterIP"`, sets `type = "LoadBalancer"` and `loadBalancerClass = "tailscale"`, returns `sync_state = Pending`.
2. **Toggle ON (`NodePort` -> Tailscale `LoadBalancer`):** Preserves both `previous-type = "NodePort"` and explicit `nodePort` mappings in `previous-node-ports`.
3. **Toggle OFF (`LoadBalancer` -> `ClusterIP`):** Restores `ClusterIP`, sets `loadBalancerClass = None`, clears auto-allocated `nodePort` and `healthCheckNodePort`, removes panel annotations, returns `sync_state = Disabled`.
4. **Toggle OFF (`LoadBalancer` -> `NodePort`):** Restores `NodePort` and original explicit `nodePort` mappings, clears `loadBalancerClass`, removes panel annotations.
5. **Toggle OFF Without Annotation:** Defaults safely to `ClusterIP` and clears `nodePort`s.
6. **Idempotent Toggles:** Enabling when already enabled (or disabling when already disabled) performs no unnecessary write.
7. **Guardrail Rejection:** Toggling `default/kubernetes`, `ExternalName`, `tailscale.com/managed=true`, or foreign `LoadBalancer` fails with `Conflict` without mutating state.
8. **External URL Synthesis:** Verifies MagicDNS `hostname` + IPv4 `ip` across ports `80` (`http://host`), `443` (`https://host`), `8080` (`http://host:8080`), `8443` (`https://host:8443`), and `UDP/53` (`clickable: false`).
