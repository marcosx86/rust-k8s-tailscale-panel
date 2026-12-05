# Spec 03 — REST API Contracts & OpenAPI 3.1

> **Depends on:** [`specs/02-tailscale-toggle-and-sync.md`](02-tailscale-toggle-and-sync.md)
> **Commit Scope:** `feat(api)`

---

## 1. Purpose

Expose clean, validated JSON REST endpoints for inspecting visible Kubernetes Services, toggling Tailscale LoadBalancer exposure, polling operator sync status, and exporting an always-in-sync OpenAPI 3.1 specification (`openapi/openapi.json`).

---

## 2. Endpoint Inventory

| Method | Path | Purpose | Status Codes |
| :--- | :--- | :--- | :--- |
| `GET` | `/healthz` | Process liveness probe | `200` |
| `GET` | `/readyz` | Kubernetes readiness probe | `200`, `503` |
| `GET` | `/api/v1/config` | Public UI & Tailscale panel configuration | `200` |
| `GET` | `/api/v1/services` | List all visible Services + discovery metadata | `200`, `403`, `502` |
| `GET` | `/api/v1/services/{namespace}/{name}` | Fetch single Service (used for polling external URL) | `200`, `400`, `403`, `404`, `502` |
| `PATCH` | `/api/v1/services/{namespace}/{name}/tailscale` | Toggle Tailscale LoadBalancer ON/OFF | `200`, `400`, `403`, `404`, `409`, `422`, `502` |
| `GET` | `/api/v1/openapi.json` | Live OpenAPI 3.1 specification document | `200` |

---

## 3. Request & Response Schemas

### 3.1 `GET /api/v1/config`
```json
{
  "load_balancer_class": "tailscale",
  "previous_type_annotation": "tailscale-panel.io/previous-type",
  "poll_interval_ms": 2000,
  "poll_timeout_ms": 120000
}
```

### 3.2 `GET /api/v1/services`
Query parameters (all optional):
- `namespace=<str>`: Filter result set to a single namespace.
- `search=<str>`: Case-insensitive substring match against `namespace`, `name`, or `external_urls[*].url`.
- `tailscale_only=<bool>`: When `true`, return only Services with `tailscale_enabled == true`.

Response (`200 OK`):
```json
{
  "discovery_scope": "cluster",
  "namespaces": [],
  "warnings": [],
  "total": 2,
  "services": [
    {
      "namespace": "apps",
      "name": "grafana",
      "uid": "a1b2c3d4",
      "resource_version": "41209",
      "service_type": "LoadBalancer",
      "cluster_ip": "10.96.12.34",
      "load_balancer_class": "tailscale",
      "tailscale_enabled": true,
      "previous_type": "ClusterIP",
      "can_toggle": true,
      "guard_reason": null,
      "sync_state": "ready",
      "ports": [
        { "name": "http", "port": 80, "target_port": "3000", "protocol": "TCP", "node_port": 31204 }
      ],
      "ingress": [
        { "hostname": "apps-grafana.tailnet-abc.ts.net", "ip": "100.64.12.9" }
      ],
      "external_urls": [
        { "url": "http://apps-grafana.tailnet-abc.ts.net", "scheme": "http", "port": 80, "host_kind": "hostname", "clickable": true }
      ],
      "annotations": {
        "tailscale-panel.io/previous-type": "ClusterIP"
      }
    }
  ]
}
```

### 3.3 `GET /api/v1/services/{namespace}/{name}`
Returns a single `ServiceSummary` object (`200 OK`), used by the UI polling loop until `sync_state == "ready"` and `external_urls` is populated.

### 3.4 `PATCH /api/v1/services/{namespace}/{name}/tailscale`
Request body:
```json
{
  "enabled": true
}
```
Response (`200 OK`): Updated `ServiceSummary` object.

---

## 4. Input Validation & Error Contract

### DNS-1123 Path Validation
- Both `{namespace}` and `{name}` MUST match Kubernetes DNS-1123 label rules (`1..=63` chars, lowercase ASCII alphanumeric or `-`, starting and ending with alphanumeric).
- Reject invalid inputs (including path traversal attempts or uppercase characters) with `400 Bad Request`.

### Structured Error Envelope (`ApiError`)
```json
{
  "error": {
    "code": "guardrail_blocked",
    "message": "Service default/kubernetes cannot be mutated by Tailscale panel",
    "details": {
      "guard_reason": "kubernetes_system_service"
    }
  }
}
```

| Error Condition | HTTP Status | `error.code` |
| :--- | :--- | :--- |
| Invalid `{namespace}` or `{name}` | `400` | `invalid_identifier` |
| Malformed JSON body | `422` / `400` | `invalid_payload` |
| Kubernetes RBAC `403` | `403` | `forbidden` |
| Service not found | `404` | `not_found` |
| Guardrail violation or `resourceVersion` conflict | `409` | `guardrail_blocked` \| `conflict` |
| Upstream Kubernetes API error | `502` | `kubernetes_upstream_error` |
| Kubernetes client unavailable | `503` | `not_ready` |

---

## 5. OpenAPI 3.1 Generation & Sync

- Derive `utoipa::OpenApi` across all REST request/response types and handlers.
- Provide a library function `export_openapi_json()` and binary flag `--export-openapi` (or test-verified snapshot) writing pretty JSON to `openapi/openapi.json`.
- **Mandatory Sync Check:** An integration test MUST assert that `openapi/openapi.json` on disk matches `ApiDoc::openapi().to_pretty_json()` byte-for-byte.

---

## 6. Test Matrix (`tests/rest_api_and_openapi.rs`)

1. **`GET /api/v1/config`:** Returns configured `load_balancer_class`, `poll_interval_ms`, and `poll_timeout_ms`.
2. **`GET /api/v1/services` Filtering:** Tests unfiltered list, `?namespace=apps`, `?search=graf`, and `?tailscale_only=true`.
3. **`GET /api/v1/services/{ns}/{name}`:** Returns `200` for existing service, `404` for missing service, `400` for invalid DNS-1123 name (`Invalid_Name`).
4. **`PATCH .../tailscale` Lifecycle:** Toggle ON -> `GET` simulates operator adding `ingress.hostname` -> returns `sync_state: "ready"` + `external_urls` -> Toggle OFF -> reverts cleanly to `ClusterIP`.
5. **Guardrail & Error Envelope:** `PATCH` on `default/kubernetes` returns `409` with `error.code == "guardrail_blocked"`.
6. **OpenAPI Snapshot Parity:** `GET /api/v1/openapi.json` returns `200` valid JSON and matches committed `openapi/openapi.json`.
