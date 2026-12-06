# Spec 07 — Real-Time Kubernetes Watch & Server-Sent Events (SSE)

> **Depends on:** [`specs/04-embedded-web-ui.md`](04-embedded-web-ui.md)
> **RBAC Impact:** None (uses existing `watch` verb on `services` in `deploy/kubernetes/rbac/`)
> **Commit Scope:** `feat(k8s)` / `feat(api)` / `feat(ui)`

---

## 1. Purpose

Eliminate waiting for client polling timers by streaming live Kubernetes `v1/Service` changes (such as `tailscale-operator` populating `status.loadBalancer.ingress` or external `kubectl` edits) over Server-Sent Events (`GET /api/v1/events`), while keeping automatic HTTP polling fallback when SSE is disabled or disconnected.

---

## 2. Configuration Additions (`src/config.rs`, `.env.example`, `config.example.toml`)

| Field | Type | Default | Env Var |
| :--- | :--- | :--- | :--- |
| `ui.sse_enabled` | `bool` | `true` | `TS_PANEL__UI__SSE_ENABLED` |
| `ui.sse_heartbeat_ms` | `u64` | `15000` | `TS_PANEL__UI__SSE_HEARTBEAT_MS` |

Validation: `ui.sse_heartbeat_ms >= 1000`.
Expose `sse_enabled: bool` in `GET /api/v1/config` (`PublicConfigResponse`).

---

## 3. Background Watcher & Broadcast Hub (`src/k8s/watcher.rs`)

- Use `kube::runtime::watcher` with `Api::<Service>::all(client)` when `discovery_scope == Cluster`, or one watcher task per resolved fallback namespace when `discovery_scope == Namespaced`.
- Respect `kubernetes.exclude_namespaces` before publishing events.
- Map each `watcher::Event<Service>` into a typed `PanelEvent`:
  - `ServiceUpsert(ServiceSummary)` on `Apply` / `InitApply`
  - `ServiceDelete { namespace: String, name: String }` on `Delete`
  - `DiscoveryReset` on `InitDone` (signals connected UIs to re-sync full list if needed)
- Broadcast via `tokio::sync::broadcast::Sender<PanelEvent>` (bounded capacity `256`; slow subscribers receive `Lagged` and trigger a clean `GET /api/v1/services` resync).
- Note: Do NOT crash the process if watch permissions fail; log a warning and allow HTTP polling to continue seamlessly.

---

## 4. SSE Endpoint (`GET /api/v1/events`)

- Implemented in `src/api/events.rs` returning `axum::response::Sse<impl Stream<Item = Result<Event, Infallible>>>`.
- Event types:
  - `event: service_upsert` -> JSON `ServiceSummary`
  - `event: service_delete` -> `{"namespace": "...", "name": "..."}`
  - `event: resync` -> `{}`
  - `event: heartbeat` (or SSE comment `: keep-alive`) emitted every `ui.sse_heartbeat_ms`
- Returns `503 Service Unavailable` (`not_ready`) if `ui.sse_enabled == false` or broadcast bus is uninitialized, or cleanly streams events in test mode when wired to a mock sender.
- Include `GET /api/v1/events` in OpenAPI (`openapi/openapi.json`).

---

## 5. Embedded UI Integration (`assets/app.js`)

- On init, if `config.sse_enabled === true` and `window.EventSource` exists:
  - Open `new EventSource("/api/v1/events")`.
  - On `service_upsert`: upsert row in `state.services`, cancel active poll timer for that Service if `sync_state !== "pending"`, and re-render.
  - On `service_delete`: remove row from `state.services`, cancel poll timer, and re-render.
  - On `resync`: call `refreshServices()`.
  - Display a subtle live status indicator (`Live` green dot when connected, `Polling fallback` when disconnected/reconnecting).
  - Keep the existing `poll_interval_ms` / `poll_timeout_ms` polling loop as fallback whenever `EventSource` is unavailable or `readyState !== EventSource.OPEN`.

---

## 6. Test Matrix (`tests/realtime_sse.rs`)

1. **SSE Stream Delivers `service_upsert` & `service_delete`:** Injecting `PanelEvent`s into the broadcast sender streams valid SSE `event:` and `data:` frames over `GET /api/v1/events`.
2. **Heartbeat Emission:** Idle stream emits keep-alive heartbeat within configured interval.
3. **Excluded Namespace Suppression:** Watcher filter drops events from `exclude_namespaces`.
4. **Lagged Subscriber Handling:** Overflowing the broadcast channel triggers a `resync` event rather than panicking or closing the stream.
5. **Disabled SSE Config:** When `ui.sse_enabled = false`, `GET /api/v1/config` reports `sse_enabled: false`.
