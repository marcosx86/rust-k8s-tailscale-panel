# Spec 01 — Kubernetes Discovery, RBAC Fallback & Guardrails

> **Depends on:** [`specs/00-architecture-and-config.md`](00-architecture-and-config.md)
> **Commit Scope:** `feat(k8s)`

---

## 1. Purpose

Provide a clean Kubernetes client & repository abstraction that discovers all `v1/Service` resources visible under the application's RBAC permissions—attempting cluster-wide discovery first and automatically falling back on `403 Forbidden`—and maps raw Kubernetes Services into safe domain models with mutation guardrails.

---

## 2. Kubernetes Client Initialization (`src/k8s/client.rs`)

| `kubernetes.mode` | Behavior |
| :--- | :--- |
| `in_cluster` | Uses `kube::Config::incluster()` exclusively. Fails startup/readiness if not inside a pod. |
| `kubeconfig` | Loads `kubernetes.kubeconfig_path` (or default `~/.kube/config` / `KUBECONFIG`) with optional `kubernetes.context`. |
| `auto` | Attempts `incluster()` first; if in-cluster env/SA files are absent, falls back to kubeconfig resolution. |

---

## 3. Repository Abstraction (`src/k8s/repository.rs`)

Define an object-safe async trait (`#[async_trait::async_trait]` or boxed future trait):

```rust
pub trait ServiceRepository: Send + Sync {
    async fn list_services(&self) -> Result<ServiceListResult, AppError>;
    async fn get_service(&self, namespace: &str, name: &str) -> Result<k8s_openapi::api::core::v1::Service, AppError>;
    async fn replace_or_patch_service(
        &self,
        namespace: &str,
        name: &str,
        patch_or_service: &ServiceMutation,
    ) -> Result<k8s_openapi::api::core::v1::Service, AppError>;
    async fn check_readiness(&self) -> Result<(), AppError>;
}
```

### Discovery & `403 Forbidden` Fallback Algorithm

```text
1. Attempt cluster-wide list: Api::<Service>::all(client).list(&ListParams::default())
   ├── Success -> discovery_scope = DiscoveryScope::Cluster
   │              namespaces_queried = []
   │              Return all services (minus exclude_namespaces)
   └── 403 Forbidden -> Fall back to namespace-scoped listing:
       Resolve candidate namespaces in order:
         a) config.kubernetes.namespaces (if non-empty)
         b) Read file at config.kubernetes.pod_namespace_path (trimmed)
         c) Env var POD_NAMESPACE (trimmed, if non-empty)
         d) Active kubeconfig default namespace (if mode is kubeconfig/auto)
         e) ["default"]
       Remove any namespace present in exclude_namespaces.
       For each resolved namespace:
         Call Api::<Service>::namespaced(client, ns).list(&ListParams::default())
         - If 403 Forbidden on a specific namespace while others succeed:
           record warning in `warnings` list and continue (if ALL namespaces return 403, return AppError::Forbidden).
       Set discovery_scope = DiscoveryScope::Namespaced
       Set namespaces_queried = resolved namespaces
```

### Deterministic Ordering & Filtering
- Exclude any Service whose `metadata.namespace` is in `config.kubernetes.exclude_namespaces`.
- Sort returned Services deterministically by `(namespace.to_lowercase(), name.to_lowercase())`.

---

## 4. Guardrail Classification (`src/domain/service.rs`)

Each discovered `v1/Service` is evaluated for Tailscale toggle eligibility (`can_toggle: bool`, `guard_reason: Option<GuardReason>`):

| Condition (Checked in Order) | `can_toggle` | `GuardReason` | Explanation |
| :--- | :--- | :--- | :--- |
| `namespace == "default" && name == "kubernetes"` | `false` | `kubernetes_system_service` | Core Kubernetes API server Service must never be mutated. |
| `spec.type == Some("ExternalName")` | `false` | `unsupported_service_type` | `ExternalName` cannot be converted to `LoadBalancer`. |
| `spec.clusterIP == Some("None")` AND (`spec.ports` is empty/absent) | `false` | `unsupported_service_type` | Portless headless Service cannot be exposed via Tailscale LoadBalancer. |
| `metadata.labels["tailscale.com/managed"] == "true"` | `false` | `tailscale_managed_proxy` | Internal proxy Service created by `tailscale-operator` itself. |
| `spec.type == Some("LoadBalancer")` AND `spec.loadBalancerClass` is `Some(c)` where `c != config.tailscale.load_balancer_class` | `false` | `foreign_load_balancer` | Managed by another LoadBalancer controller (e.g., MetalLB, AWS NLB). |
| Otherwise | `true` | `None` | Safe to toggle Tailscale `LoadBalancer` ON or OFF. |

> **Edge Case — Existing `LoadBalancer` with `loadBalancerClass: None`:**
> Treated as `foreign_load_balancer` if `status.loadBalancer.ingress` is non-empty and the panel did not create it (no `tailscale-panel.io/previous-type` annotation), preventing accidental hijacking of cloud/MetalLB default LoadBalancers. If `spec.type == "LoadBalancer"` and `loadBalancerClass == None` and no ingress exists yet, allow explicit guarding as `foreign_load_balancer` unless already `loadBalancerClass == "tailscale"`.

---

## 5. Test Matrix (`tests/k8s_discovery_fallback.rs`)

1. **Cluster-Wide Discovery Success:** Mock returns services across `default`, `apps`, and `monitoring`; `discovery_scope == Cluster`, sorted by `(namespace, name)`.
2. **`403` Fallback to Configured Namespaces:** Cluster-wide list returns `403`; configured `namespaces = ["team-a", "team-b"]` are queried; `discovery_scope == Namespaced`.
3. **`403` Fallback to Pod Namespace File:** Cluster-wide list returns `403` with empty `namespaces`; temp file at `pod_namespace_path` containing `"staging\n"` is read and queried.
4. **Partial `403` Across Multiple Namespaces:** `team-a` succeeds, `team-b` returns `403`; returns `team-a` services + non-fatal warning for `team-b`.
5. **All Namespaces `403`:** Returns `AppError::Forbidden`.
6. **`exclude_namespaces` Filtering:** Services in excluded namespaces are omitted in both cluster and namespaced modes.
7. **Guardrail Classification Matrix:** Unit tests verifying all 4 `GuardReason` variants and eligible `ClusterIP` / `NodePort` / Tailscale `LoadBalancer` services.
