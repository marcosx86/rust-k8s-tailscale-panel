# Spec 04 — Embedded Web UI & Live External URL Polling

> **Depends on:** [`specs/03-rest-api-and-openapi.md`](03-rest-api-and-openapi.md)
> **Commit Scope:** `feat(ui)`

---

## 1. Purpose

Deliver a fast, self-contained, zero-build-step web dashboard embedded directly inside the Rust binary to browse visible Kubernetes Services, toggle Tailscale LoadBalancer exposure with one switch button, and automatically poll for external Tailscale URLs reconciled by `tailscale-operator`.

---

## 2. Static Asset Routes & Security Headers

| Route | Content-Type | Source File (via `include_str!`) |
| :--- | :--- | :--- |
| `GET /` | `text/html; charset=utf-8` | `assets/index.html` |
| `GET /assets/styles.css` | `text/css; charset=utf-8` | `assets/styles.css` |
| `GET /assets/app.js` | `application/javascript; charset=utf-8` | `assets/app.js` |

### Response Security Headers
Every HTML/UI route sets:
- `X-Content-Type-Options: nosniff`
- `X-Frame-Options: DENY`
- `Referrer-Policy: no-referrer`
- `Content-Security-Policy: default-src 'self'; style-src 'self'; script-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'`

*(All CSS and JS must live in external `/assets/styles.css` and `/assets/app.js`—no inline `<script>` or `<style>` blocks—so strict CSP holds without `'unsafe-inline'`.)*

---

## 3. UI Layout & User Controls

### 3.1 Top Header & Toolbar
- Application title (`Tailscale K8s Panel`) + live **Discovery Scope Badge**:
  - `Cluster-wide` when `discovery_scope == "cluster"`
  - `Namespaced: ns1, ns2` when `discovery_scope == "namespaced"` (with warning banner if `warnings` is non-empty)
- Search input (filters Services client-side immediately or via query).
- Namespace filter dropdown (populated from discovered Services).
- `"Tailscale only"` filter checkbox.
- Manual `"Refresh"` button + last-updated timestamp.

### 3.2 Services Table / Cards
Each Service row displays:
1. **Service Identity:** `namespace / name` and `ClusterIP` address.
2. **Type & Class Badges:** Current `service_type` (`ClusterIP`, `NodePort`, `LoadBalancer`) and `loadBalancerClass` (`tailscale` or foreign class).
3. **Ports:** Compact chips (e.g., `80/TCP`, `443/TCP`).
4. **Tailscale Switch (`<button role="switch" aria-checked="true|false">`):**
   - Visual toggle switch (`aria-label="Toggle Tailscale LoadBalancer for {namespace}/{name}"`).
   - Disabled when `can_toggle == false`, displaying a clear badge/tooltip explaining `guard_reason` (e.g., `Protected system service`, `Managed by tailscale-operator`, `Foreign LoadBalancer`).
   - Shows busy/spinner state while `PATCH` request is in-flight, preventing double-clicks.
5. **Sync Status & External LoadBalancer URL(s):**
   - `disabled`: Muted `"Not exposed"` label.
   - `pending`: Animated `"Syncing with tailscale-operator..."` indicator while polling.
   - `ready`: Green `"Ready"` badge + clickable `<a href="..." target="_blank" rel="noopener noreferrer">` external URL(s) + `"Copy"` button per URL with visual `"Copied!"` feedback.
   - `conflict`: Amber warning badge explaining `guard_reason`.

---

## 4. Client-Side External URL Polling State Machine

On initialization:
1. Fetch `GET /api/v1/config` to read `poll_interval_ms` (default `2000`) and `poll_timeout_ms` (default `120000`).
2. Fetch `GET /api/v1/services`.
3. For any Service already in `tailscale_enabled == true && sync_state == "pending"`, automatically start polling.

When user clicks the Tailscale switch ON for `{namespace}/{name}`:
1. Send `PATCH /api/v1/services/{namespace}/{name}/tailscale` with `{"enabled": true}`.
2. Update row immediately with returned `ServiceSummary`.
3. If `sync_state == "pending"`:
   - Poll `GET /api/v1/services/{namespace}/{name}` every `poll_interval_ms` (`2000ms`) for the first `30_000ms`, then back off to `5000ms` until `poll_timeout_ms` (`120_000ms`) elapses.
   - **Stop conditions:**
     - `sync_state == "ready"` (external URL appears) -> update row, stop polling.
     - `tailscale_enabled == false` (user toggled OFF while pending) -> cancel timer immediately.
     - Timeout reached -> display `"Still waiting on tailscale-operator"` with a `"Check again"` button to restart polling.
4. All DOM updates use `textContent` / safe DOM APIs (zero `innerHTML` interpolation of untrusted Kubernetes strings) to prevent XSS from malicious Service annotations or names.

---

## 5. Test Matrix (`tests/embedded_ui.rs`)

1. **`GET /` Serves Valid HTML:** Returns `200 OK`, `text/html`, contains `<button` / root mount container, and includes CSP + `X-Frame-Options: DENY` headers.
2. **`GET /assets/styles.css` & `/assets/app.js`:** Return `200 OK` with expected MIME types and non-empty embedded content; no inline `<script>` in `index.html`.
3. **Unknown Asset Path:** `GET /assets/missing.js` returns `404 Not Found`.
