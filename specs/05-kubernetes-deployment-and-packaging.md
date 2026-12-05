# Spec 05 — Kubernetes Deployment, RBAC & Container Packaging

> **Depends on:** [`specs/04-embedded-web-ui.md`](04-embedded-web-ui.md)
> **Commit Scope:** `feat(deploy)`

---

## 1. Purpose

Package `rust-k8s-tailscale-panel` as a hardened, minimal container image and provide production-ready Kustomize manifests supporting both cluster-wide and namespace-scoped RBAC deployments.

---

## 2. Container Image (`Dockerfile`)

- **Builder stage:** Official `rust` image compiling `--release --locked` binary (`rust-k8s-tailscale-panel`).
- **Runtime stage:** Minimal distroless or `debian:bookworm-slim` / `gcr.io/distroless/cc-debian12:nonroot` image with CA certificates included (`ca-certificates` for Kubernetes API TLS).
- Runs as non-root UID `65532` (or `10001`).
- Exposes port `8080`.
- Entrypoint: `["/usr/local/bin/rust-k8s-tailscale-panel"]`.

---

## 3. Kubernetes Manifests (`deploy/kubernetes/`)

### 3.1 `base/`
- `serviceaccount.yaml`: `ServiceAccount` `rust-k8s-tailscale-panel` (`automountServiceAccountToken: true`).
- `deployment.yaml`:
  - `replicas: 1`
  - Env vars: `TS_PANEL__SERVER__PORT=8080`, `TS_PANEL__LOG__FORMAT=json`, `TS_PANEL__KUBERNETES__MODE=in_cluster`, and Downward API `POD_NAMESPACE` (`fieldRef: metadata.namespace`).
  - Probes:
    - `livenessProbe`: HTTP `GET /healthz` on port `8080`
    - `readinessProbe`: HTTP `GET /readyz` on port `8080`
  - Hardened `securityContext`:
    - Pod: `runAsNonRoot: true`, `seccompProfile: { type: RuntimeDefault }`
    - Container: `allowPrivilegeEscalation: false`, `readOnlyRootFilesystem: true`, `capabilities: { drop: ["ALL"] }`
  - Conservative resource requests & limits (`cpu: 25m / 200m`, `memory: 32Mi / 128Mi`).
- `service.yaml`:
  - `ClusterIP` Service exposing port `80` -> `targetPort: 8080` (operators may optionally expose the panel itself via Tailscale!).
- `kustomization.yaml`: Aggregates `serviceaccount.yaml`, `deployment.yaml`, `service.yaml`.

### 3.2 `rbac/cluster-wide/`
- `clusterrole.yaml`:
  - `rules`:
    - `apiGroups: [""]`
    - `resources: ["services"]`
    - `verbs: ["get", "list", "watch", "patch", "update"]`
- `clusterrolebinding.yaml`: Binds `ClusterRole` to `ServiceAccount` `rust-k8s-tailscale-panel`.
- `kustomization.yaml`: References `../../base` + cluster RBAC files.

### 3.3 `rbac/namespaced/`
- `role.yaml`: Same least-privilege rules scoped to a single namespace (`services` only).
- `rolebinding.yaml`: Binds `Role` to `ServiceAccount` `rust-k8s-tailscale-panel`.
- `kustomization.yaml`: References `../../base` + namespaced RBAC files.

---

## 4. Test Matrix (`tests/k8s_manifests.rs`)

1. **YAML Validity:** Every `.yaml` file under `deploy/kubernetes/` parses cleanly with `serde_yaml`.
2. **Least-Privilege RBAC Enforcement:** Assert that `clusterrole.yaml` and `role.yaml` ONLY reference `resources: ["services"]` (no `secrets`, `pods`, `*`, or `cluster-admin`).
3. **Security Context Enforcement:** Assert `deployment.yaml` enforces `runAsNonRoot: true`, `readOnlyRootFilesystem: true`, `allowPrivilegeEscalation: false`, `capabilities.drop` contains `"ALL"`, and configures both `/healthz` and `/readyz` probes.
4. **Dockerfile Checks:** Assert `Dockerfile` exists, uses multi-stage build, and drops root privileges (`USER`).
