# Spec 06 — Custom MagicDNS Hostname & ProxyGroup / ProxyClass Annotations

> **Depends on:** [`specs/04-embedded-web-ui.md`](04-embedded-web-ui.md)
> **RBAC Impact:** None (uses existing `services` `get`/`patch`/`update` permissions)
> **Commit Scope:** `feat(tailscale)` / `feat(api)` / `feat(ui)`

---

## 1. Purpose

Allow operators to configure the three primary `tailscale-operator` Service metadata annotations directly from the panel without writing raw YAML:
- `tailscale.com/hostname` — custom MagicDNS hostname prefix (instead of default `<namespace>-<name>`).
- `tailscale.com/proxy-group` — attach the Service to a shared high-availability `ProxyGroup` StatefulSet.
- `tailscale.com/proxy-class` — customize the standalone proxy Pod/StatefulSet using a `ProxyClass`.

---

## 2. Domain Model & Validation Rules

### 2.1 `ServiceSummary` Additions (`src/domain/service.rs`)
Expose structured annotation fields on `ServiceSummary` (while keeping `annotations` map intact):
- `tailscale_hostname: Option<String>` (`metadata.annotations["tailscale.com/hostname"]`)
- `proxy_group: Option<String>` (`metadata.annotations["tailscale.com/proxy-group"]`)
- `proxy_class: Option<String>` (`metadata.annotations["tailscale.com/proxy-class"]`)

### 2.2 Validation Rules
- All three values, when provided as non-empty strings, are trimmed and MUST pass `is_valid_dns_1123_label` (`1..=63` chars, `[a-z0-9-]`, starting and ending with `[a-z0-9]`).
- Passing `Some("")` (empty/whitespace-only) or `Some(null)` clears the annotation key from `metadata.annotations`.
- Passing `None` leaves the existing annotation key untouched (partial update semantics).
- Guarded Services (`can_toggle == false`, e.g., `default/kubernetes`, `tailscale.com/managed=true`, `ExternalName`, foreign `LoadBalancer`) MUST be rejected with `409 Conflict` (`error.code = "guardrail_blocked"`).

---

## 3. REST API Contract (`src/api/services.rs` & OpenAPI)

### `PATCH /api/v1/services/{namespace}/{name}/annotations`
Request body (`UpdateTailscaleAnnotationsRequest`):
```json
{
  "hostname": "grafana",
  "proxy_group": "ingress-proxies",
  "proxy_class": null
}
```
- Uses double-option / tri-state deserialization (`Missing` = keep existing, `Some(None)` / `Some(Some(""))` = remove annotation, `Some(Some(val))` = validate DNS-1123 and set annotation).
- Returns `200 OK` with updated `ServiceSummary`.
- Error mapping:
  - `400 Bad Request` (`invalid_identifier`) for invalid `{namespace}`, `{name}`, or annotation value failing DNS-1123.
  - `404 Not Found` (`not_found`) if Service does not exist.
  - `409 Conflict` (`guardrail_blocked` or `conflict`) if guarded or `resourceVersion` conflicts after 1 retry.
- Re-export `openapi/openapi.json` so OpenAPI parity tests remain green.

---

## 4. Embedded UI Changes (`assets/`)

- Add an expandable **"Settings"** action button per toggleable Service row (or inline collapsible drawer).
- Inputs:
  - **MagicDNS Hostname** (`tailscale.com/hostname`) — text input with DNS-1123 placeholder (`e.g. grafana`).
  - **ProxyGroup** (`tailscale.com/proxy-group`) — text input (upgraded automatically to select/datalist when Spec `09` CRD discovery is enabled).
  - **ProxyClass** (`tailscale.com/proxy-class`) — text input (upgraded automatically to select/datalist when Spec `09` CRD discovery is enabled).
- **Save** and **Clear** actions call `PATCH /api/v1/services/{namespace}/{name}/annotations`, display validation errors in `#error-banner`, and trigger status sync polling if `tailscale_enabled == true`.

---

## 5. Test Matrix (`tests/tailscale_annotations.rs`)

1. **Set Annotations:** `PATCH .../annotations` sets `tailscale.com/hostname`, `tailscale.com/proxy-group`, and `tailscale.com/proxy-class` and surfaces them on `ServiceSummary`.
2. **Partial Update & Clear:** Omitting `hostname` preserves it while setting `proxy_group: null` or `""` removes only `tailscale.com/proxy-group`.
3. **DNS-1123 Validation:** Invalid values (`"My_App"`, `"-bad"`, >63 chars) return `400 Bad Request` without mutating Kubernetes.
4. **Guardrail Enforcement:** Mutating annotations on `default/kubernetes` or `tailscale.com/managed=true` returns `409 Conflict` (`guardrail_blocked`).
5. **OpenAPI Parity:** Updated `openapi/openapi.json` matches `ApiDoc::openapi().to_pretty_json()`.
