# Repository Agent Directives (`rust-k8s-tailscale-panel`)

## 1. MANDATORY: Git Commit at End of Every Prompt Execution

**Hard Directive:** Whenever a prompt execution creates, modifies, or deletes any file in this repository, you **MUST** stage those changes and create a descriptive git commit **before finishing your final response**.

### Commit Rules & Hygiene

1. **One Logical Commit Per Prompt Round:**
   - Do not leave uncommitted changes in the working tree at the end of a prompt execution.
   - Support incremental, spec-by-spec delivery (one spec module per commit when building out the specification roadmap).
   - Stage only the files intended for the repository (`git add ...`) and verify `git status --short` is clean before concluding.
2. **Conventional Commits Format:**
   - `feat(<scope>): ...`, `fix(<scope>): ...`, `docs(<scope>): ...`, `refactor(<scope>): ...`, `test(<scope>): ...`, `chore(<scope>): ...`.
   - Common scopes: `k8s`, `rbac`, `services`, `tailscale`, `api`, `ui`, `config`, `telemetry`, `deploy`, `specs`, `agent`, `ci`.
3. **Never Commit Secrets or Generated Artifacts:**
   - Never commit `.env`, `config.toml` (only `.env.example` and `config.example.toml` are committed), `*.local.toml`, `*kubeconfig*`, `*.kubeconfig`, ServiceAccount tokens, Tailscale auth/API keys, or TLS private keys (`*.pem`, `*.key`).
   - Never commit `target/` or runtime cache directories (`.cache/`).
4. **Keep `specs/`, OpenAPI, & Manifests in Sync:**
   - Include updated `SPEC.md`, `specs/*.md`, `openapi/openapi.json` (once API spec `03` is implemented), `.env.example`, `config.example.toml`, `deploy/`, code, and tests cleanly within their logical commit(s).

---

## 2. MANDATORY: Spec-Driven Development (`SPEC.md` -> `specs/` -> Implementation)

**Hard Directive:** This repository follows strict spec-driven development. Architecture and feature specifications live in `specs/00`–`09` and originate from [`SPEC.md`](SPEC.md) and [`ROADMAP.md`](ROADMAP.md).

### Workflow Rules

1. **Source of Truth:**
   - Treat `SPEC.md`, `specs/00`–`09`, [`ROADMAP.md`](ROADMAP.md), and [`openapi/openapi.json`](openapi/openapi.json) as the canonical specification for architecture, API/data contracts, configuration, toolchain conventions, non-negotiables, and observable behavior.
2. **Discuss & Confirm Before Editing:**
   - Any proposed modification to behavior, architecture, schemas, API contracts, configuration, or repository structure **MUST** first be discussed with concrete suggestions and explicitly confirmed by the user before modifying `SPEC.md` or `specs/*.md`.
3. **Propagate in Strict Order (`SPEC.md` / `specs/` -> Project):**
   - Once confirmed, **first** integrate the change into `SPEC.md` and the affected `specs/*.md` files (and `.env.example` or `config.example.toml` when configuration changes), **then** replicate those specifications into the codebase and tests, and re-export `openapi/openapi.json` when API schemas or routes change.
   - Do not implement un-specced behavior ahead of `specs/*.md`.

---

## 3. MANDATORY: Use-Case Driven Test Coverage

**Hard Directive:** Every feature and modification must have automated test coverage modeled around concrete use cases aligned with [`SPEC.md`](SPEC.md) and `specs/00`–`09`.

### Testing Rules

1. **Cover Real Project Use Cases:**
   - Add or update unit and integration tests covering:
     - Layered configuration precedence (`defaults` -> `config.toml` -> `.env`/environment variables -> programmatic overrides), kubeconfig/in-cluster client initialization, structured telemetry, and `/healthz` + `/readyz` probes.
     - Kubernetes RBAC discovery: cluster-wide `Service` listing first, automatic fallback on `403 Forbidden` to configured namespaces or active pod/kubeconfig namespace, deterministic sorting, and service guardrail classification.
     - Tailscale `LoadBalancer` toggle mutations: enabling `spec.type = "LoadBalancer"` + `spec.loadBalancerClass = "tailscale"` while recording `tailscale-panel.io/previous-type` (and `tailscale-panel.io/previous-node-ports` when `NodePort`); disabling cleanly back to the saved type (defaulting to `ClusterIP`), clearing `spec.loadBalancerClass` and clearing `spec.ports[*].nodePort` / `spec.healthCheckNodePort` when reverting to `ClusterIP`; rejecting mutations on guarded services (`default/kubernetes`, `ExternalName`, headless `clusterIP: None` without ports, `tailscale.com/managed=true`, or foreign `LoadBalancer` controllers).
     - `tailscale-operator` status & external URL sync/polling: computing `sync_state` (`disabled`, `pending`, `ready`, `conflict`), extracting `status.loadBalancer.ingress` (`hostname` MagicDNS FQDN and `ip`), synthesizing external URLs from `ingress` + `spec.ports`, and serving `GET /api/v1/services/{namespace}/{name}` for live UI polling.
     - Embedded Web UI routes & security headers, OpenAPI 3.1 schema sync (`openapi/openapi.json`), Kubernetes manifest schema/RBAC verification (`deploy/kubernetes/`), structured logging without token/cert leakage, DNS-1123 path validation, and structured JSON error contracts.
2. **Verify Before Committing:**
   - Once the Rust crate exists (from Spec `00` onward), run and pass the verification commands defined in `SPEC.md` before concluding any code or behavior change:
     - `cargo fmt --check`
     - `cargo clippy --all-targets -- -D warnings`
     - `cargo test`
   - Note: If `cargo` is not on the default shell `PATH`, invoke `%USERPROFILE%\.cargo\bin\cargo.exe` (or prepend `%USERPROFILE%\.cargo\bin` to `PATH`).

---

## 4. Two-Phase Turn Protocol (Bridging Directives #1 & #3)

1. **Turn Phase A — Proposal / Discussion (Read-Only):**
   - When proposing unconfirmed changes to specs, architecture, or behavior, inspect without modifying repository files, present concrete options/test plans, and wait for user confirmation.
2. **Turn Phase B — Confirmed Execution:**
   - Execute strictly in order: update `SPEC.md` + affected `specs/*.md` (and `.env.example`/`config.example.toml` if needed) -> implement backend/UI code + tests -> export `openapi/openapi.json` if API changed -> run verification commands -> commit cleanly -> confirm `git status --short` is clean.
