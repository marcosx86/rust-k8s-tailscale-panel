# Spec 10 — Deactivation Confirmation Popup for Service & Funnel Switches

> **Depends on:** [`specs/04-embedded-web-ui.md`](04-embedded-web-ui.md), [`specs/08-ingress-and-funnel.md`](08-ingress-and-funnel.md)
> **RBAC & API Impact:** None (pure embedded Web UI safety confirmation; backend API contracts unchanged)
> **Commit Scope:** `feat(ui)`

---

## 1. Purpose

Prevent accidental service downtime or unintentional public/tailnet disconnection by requiring explicit user confirmation via a modal `<dialog>` popup whenever the operator clicks a switch in the embedded Web UI to **deactivate**:
1. **Service Tailscale LoadBalancer exposure** (`tailscale_enabled: true` -> `false`).
2. **Ingress Public Tailscale Funnel** (`funnel_enabled: true` -> `false`).

*(Enabling Service Tailscale LoadBalancer remains one-click; enabling Public Tailscale Funnel continues to use `#funnel-confirm-dialog`.)*

---

## 2. UI Confirmation Behavior (`assets/index.html`, `assets/app.js`)

### 2.1 Native `<dialog id="deactivate-confirm-dialog">`
- Add `<dialog id="deactivate-confirm-dialog" class="confirm-dialog" aria-labelledby="deactivate-dialog-title">` with:
  - Title (`#deactivate-dialog-title`)
  - Body (`#deactivate-dialog-body`)
  - Cancel button (`#deactivate-cancel-btn`)
  - Confirm button (`#deactivate-confirm-btn`, styled with `.btn-danger`)
- All dynamic text (`{namespace}/{name}`, target reversion type) MUST be written via `textContent` (zero `innerHTML`).

### 2.2 Service Tailscale Switch OFF Flow
- When `svc.tailscale_enabled === true`:
  - Clicking the switch opens `#deactivate-confirm-dialog` instead of immediately issuing `PATCH`.
  - Dialog title: `"Disable Tailscale LoadBalancer?"`
  - Dialog body: Explains that disabling Tailscale for `{namespace}/{name}` removes its Tailscale LoadBalancer endpoint and reverts `spec.type` to `svc.previous_type || "ClusterIP"`.
  - Confirm button text: `"Disable Tailscale"`
  - On **Cancel** (or native `Escape` / dialog `cancel` event): clear pending action, close dialog, keep switch `aria-checked="true"`, and send **no** network request.
  - On **Confirm**: close dialog and send `PATCH /api/v1/services/{namespace}/{name}/tailscale` with `{"enabled": false}`.

### 2.3 Ingress Public Funnel Switch OFF Flow
- When `ing.funnel_enabled === true`:
  - Clicking the Funnel switch opens `#deactivate-confirm-dialog`.
  - Dialog title: `"Disable Public Tailscale Funnel?"`
  - Dialog body: Explains that disabling Tailscale Funnel for `{namespace}/{name}` removes public internet access while keeping private tailnet Ingress intact.
  - Confirm button text: `"Disable Funnel"`
  - On **Cancel**: abort without network request.
  - On **Confirm**: close dialog and send `PATCH /api/v1/ingresses/{namespace}/{name}/funnel` with `{"enabled": false, "confirm_public_exposure": false}`.

---

## 3. Test Matrix (`tests/embedded_ui.rs`)

1. **`GET /` Contains Deactivation Confirmation Dialog:** Verify `#deactivate-confirm-dialog`, `#deactivate-dialog-title`, `#deactivate-dialog-body`, `#deactivate-cancel-btn`, and `#deactivate-confirm-btn` are present with `aria-labelledby`, zero inline `<script>` / `<style>`, and strict CSP headers intact.
2. **`GET /assets/app.js` Wires Deactivation Confirmation:** Verify `deactivate-confirm-dialog` is wired for both Service deactivation and Funnel deactivation without using `innerHTML`.
