(() => {
  "use strict";

  const state = {
    config: {
      load_balancer_class: "tailscale",
      poll_interval_ms: 2000,
      poll_timeout_ms: 120000,
      sse_enabled: true,
      capabilities: { ingress: false, crds: false },
    },
    services: [],
    ingresses: [],
    connectors: [],
    proxyGroups: [],
    proxyClasses: [],
    activeTab: "services",
    pendingFunnelTarget: null,
    pendingDeactivateAction: null,
    inFlight: new Set(),
    expandedSettings: new Set(),
    pollers: new Map(), // key -> { timerId, startedAt, timedOut }
    eventSource: null,
  };

  const els = {
    liveStatus: document.getElementById("live-status"),
    discoveryScope: document.getElementById("discovery-scope"),
    lastUpdated: document.getElementById("last-updated"),
    warningsBanner: document.getElementById("warnings-banner"),
    errorBanner: document.getElementById("error-banner"),
    tabServices: document.getElementById("tab-services"),
    tabIngresses: document.getElementById("tab-ingresses"),
    tabConnectors: document.getElementById("tab-connectors"),
    servicesView: document.getElementById("services-view"),
    ingressesView: document.getElementById("ingresses-view"),
    connectorsView: document.getElementById("connectors-view"),
    searchInput: document.getElementById("search-input"),
    namespaceFilter: document.getElementById("namespace-filter"),
    tailscaleOnly: document.getElementById("tailscale-only"),
    refreshBtn: document.getElementById("refresh-btn"),
    refreshIngressesBtn: document.getElementById("refresh-ingresses-btn"),
    refreshConnectorsBtn: document.getElementById("refresh-connectors-btn"),
    tbody: document.getElementById("services-tbody"),
    ingressesTbody: document.getElementById("ingresses-tbody"),
    connectorsTbody: document.getElementById("connectors-tbody"),
    proxyGroupOptions: document.getElementById("proxy-group-options"),
    proxyClassOptions: document.getElementById("proxy-class-options"),
    funnelDialog: document.getElementById("funnel-confirm-dialog"),
    funnelDialogBody: document.getElementById("funnel-dialog-body"),
    funnelCancelBtn: document.getElementById("funnel-cancel-btn"),
    funnelConfirmBtn: document.getElementById("funnel-confirm-btn"),
    deactivateDialog: document.getElementById("deactivate-confirm-dialog"),
    deactivateDialogTitle: document.getElementById("deactivate-dialog-title"),
    deactivateDialogBody: document.getElementById("deactivate-dialog-body"),
    deactivateCancelBtn: document.getElementById("deactivate-cancel-btn"),
    deactivateConfirmBtn: document.getElementById("deactivate-confirm-btn"),
  };

  const GUARD_LABELS = {
    kubernetes_system_service: "Protected system service",
    unsupported_service_type: "Unsupported service type",
    tailscale_managed_proxy: "Managed by tailscale-operator",
    foreign_load_balancer: "Foreign LoadBalancer controller",
  };

  function svcKey(ns, name) {
    return `${ns}/${name}`;
  }

  function showError(message) {
    if (!message) {
      els.errorBanner.classList.add("hidden");
      els.errorBanner.textContent = "";
      return;
    }
    els.errorBanner.textContent = message;
    els.errorBanner.classList.remove("hidden");
  }

  function showWarnings(warnings) {
    if (!warnings || warnings.length === 0) {
      els.warningsBanner.classList.add("hidden");
      els.warningsBanner.textContent = "";
      return;
    }
    els.warningsBanner.textContent = warnings.join(" | ");
    els.warningsBanner.classList.remove("hidden");
  }

  async function apiFetch(url, options = {}) {
    const res = await fetch(url, options);
    const text = await res.text();
    let data = null;
    try {
      data = text ? JSON.parse(text) : null;
    } catch {
      data = null;
    }
    if (!res.ok) {
      const msg =
        (data && data.error && data.error.message) ||
        `Request failed (${res.status})`;
      throw new Error(msg);
    }
    return data;
  }

  function clearNode(node) {
    while (node.firstChild) {
      node.removeChild(node.firstChild);
    }
  }

  function stopPolling(key) {
    const entry = state.pollers.get(key);
    if (entry && entry.timerId) {
      clearTimeout(entry.timerId);
    }
    state.pollers.delete(key);
  }

  function schedulePoll(ns, name, resetTimer = false) {
    const key = svcKey(ns, name);
    const existing = state.pollers.get(key);
    if (existing && existing.timerId && !resetTimer) {
      return;
    }
    if (existing && existing.timerId) {
      clearTimeout(existing.timerId);
    }

    const startedAt = resetTimer || !existing ? Date.now() : existing.startedAt;
    const elapsed = Date.now() - startedAt;
    if (elapsed >= state.config.poll_timeout_ms) {
      state.pollers.set(key, { timerId: null, startedAt, timedOut: true });
      renderTable();
      return;
    }

    const delay =
      elapsed < 30000
        ? state.config.poll_interval_ms
        : Math.max(state.config.poll_interval_ms, 5000);

    const timerId = setTimeout(async () => {
      try {
        const updated = await apiFetch(
          `/api/v1/services/${encodeURIComponent(ns)}/${encodeURIComponent(name)}`
        );
        upsertService(updated);
        if (updated.tailscale_enabled && updated.sync_state === "pending") {
          const entry = state.pollers.get(key);
          if (entry) {
            entry.timerId = null;
          }
          schedulePoll(ns, name, false);
        } else {
          stopPolling(key);
        }
      } catch {
        const entry = state.pollers.get(key);
        if (entry) {
          entry.timerId = null;
        }
        schedulePoll(ns, name, false);
      }
      renderTable();
    }, delay);

    state.pollers.set(key, { timerId, startedAt, timedOut: false });
  }

  function upsertService(updated) {
    const idx = state.services.findIndex(
      (s) => s.namespace === updated.namespace && s.name === updated.name
    );
    if (idx >= 0) {
      state.services[idx] = updated;
    } else {
      state.services.push(updated);
      state.services.sort((a, b) =>
        a.namespace.localeCompare(b.namespace) || a.name.localeCompare(b.name)
      );
      updateNamespaceOptions();
    }
  }

  function removeService(namespace, name) {
    state.services = state.services.filter(
      (s) => !(s.namespace === namespace && s.name === name)
    );
    stopPolling(svcKey(namespace, name));
    updateNamespaceOptions();
  }

  function setLiveStatus(text, isLive) {
    if (!els.liveStatus) {
      return;
    }
    els.liveStatus.textContent = text;
    els.liveStatus.className = isLive
      ? "badge badge-ready live-dot"
      : "badge badge-muted";
  }

  function connectEventStream() {
    if (!state.config.sse_enabled || typeof window.EventSource === "undefined") {
      setLiveStatus("Polling fallback", false);
      return;
    }

    if (state.eventSource) {
      state.eventSource.close();
    }

    const source = new EventSource("/api/v1/events");
    state.eventSource = source;

    source.addEventListener("open", () => {
      setLiveStatus("Live", true);
    });

    source.addEventListener("service_upsert", (ev) => {
      try {
        const updated = JSON.parse(ev.data);
        upsertService(updated);
        if (!updated.tailscale_enabled || updated.sync_state !== "pending") {
          stopPolling(svcKey(updated.namespace, updated.name));
        }
        els.lastUpdated.textContent = `Updated ${new Date().toLocaleTimeString()}`;
        renderTable();
      } catch {
        // Ignore malformed event payloads
      }
    });

    source.addEventListener("service_delete", (ev) => {
      try {
        const deleted = JSON.parse(ev.data);
        removeService(deleted.namespace, deleted.name);
        els.lastUpdated.textContent = `Updated ${new Date().toLocaleTimeString()}`;
        renderTable();
      } catch {
        // Ignore malformed event payloads
      }
    });

    source.addEventListener("resync", () => {
      refreshServices();
    });

    source.addEventListener("error", () => {
      setLiveStatus("Polling fallback", false);
      syncPollersWithServices();
    });
  }

  function syncPollersWithServices() {
    const activeKeys = new Set();
    for (const svc of state.services) {
      const key = svcKey(svc.namespace, svc.name);
      activeKeys.add(key);
      if (svc.tailscale_enabled && svc.sync_state === "pending") {
        const poller = state.pollers.get(key);
        if (!poller || (!poller.timerId && !poller.timedOut)) {
          schedulePoll(svc.namespace, svc.name, false);
        }
      } else {
        stopPolling(key);
      }
    }
    for (const key of Array.from(state.pollers.keys())) {
      if (!activeKeys.has(key)) {
        stopPolling(key);
      }
    }
  }

  function updateNamespaceOptions() {
    const current = els.namespaceFilter.value;
    const namespaces = Array.from(
      new Set(state.services.map((s) => s.namespace))
    ).sort();
    clearNode(els.namespaceFilter);

    const allOpt = document.createElement("option");
    allOpt.value = "";
    allOpt.textContent = "All namespaces";
    els.namespaceFilter.appendChild(allOpt);

    for (const ns of namespaces) {
      const opt = document.createElement("option");
      opt.value = ns;
      opt.textContent = ns;
      els.namespaceFilter.appendChild(opt);
    }

    if (namespaces.includes(current)) {
      els.namespaceFilter.value = current;
    }
  }

  function filteredServices() {
    const needle = els.searchInput.value.trim().toLowerCase();
    const ns = els.namespaceFilter.value;
    const onlyTs = els.tailscaleOnly.checked;

    return state.services.filter((svc) => {
      if (ns && svc.namespace !== ns) {
        return false;
      }
      if (onlyTs && !svc.tailscale_enabled) {
        return false;
      }
      if (needle) {
        const hitNs = svc.namespace.toLowerCase().includes(needle);
        const hitName = svc.name.toLowerCase().includes(needle);
        const hitUrl = svc.external_urls.some((u) =>
          u.url.toLowerCase().includes(needle)
        );
        if (!hitNs && !hitName && !hitUrl) {
          return false;
        }
      }
      return true;
    });
  }

  function openDeactivateDialog({ title, body, confirmLabel, onConfirm }) {
    state.pendingDeactivateAction = onConfirm;
    els.deactivateDialogTitle.textContent = title;
    els.deactivateDialogBody.textContent = body;
    els.deactivateConfirmBtn.textContent = confirmLabel;
    if (typeof els.deactivateDialog.showModal === "function") {
      els.deactivateDialog.showModal();
    }
  }

  async function applyServiceToggle(svc, nextEnabled) {
    const key = svcKey(svc.namespace, svc.name);
    if (state.inFlight.has(key) || !svc.can_toggle) {
      return;
    }

    state.inFlight.add(key);
    showError("");
    renderTable();

    try {
      const updated = await apiFetch(
        `/api/v1/services/${encodeURIComponent(svc.namespace)}/${encodeURIComponent(svc.name)}/tailscale`,
        {
          method: "PATCH",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ enabled: nextEnabled }),
        }
      );
      upsertService(updated);
      if (updated.tailscale_enabled && updated.sync_state === "pending") {
        schedulePoll(updated.namespace, updated.name, true);
      } else {
        stopPolling(key);
      }
    } catch (err) {
      showError(err.message || "Failed to toggle Tailscale LoadBalancer");
    } finally {
      state.inFlight.delete(key);
      renderTable();
    }
  }

  function onToggleSwitch(svc) {
    const key = svcKey(svc.namespace, svc.name);
    if (state.inFlight.has(key) || !svc.can_toggle) {
      return;
    }

    if (svc.tailscale_enabled) {
      const revertTarget = svc.previous_type || "ClusterIP";
      openDeactivateDialog({
        title: "Disable Tailscale LoadBalancer?",
        body: `Disabling Tailscale for ${svc.namespace}/${svc.name} removes its Tailscale LoadBalancer endpoint and reverts spec.type to ${revertTarget}.`,
        confirmLabel: "Disable Tailscale",
        onConfirm: () => applyServiceToggle(svc, false),
      });
      return;
    }

    applyServiceToggle(svc, true);
  }

  async function onSaveAnnotations(svc, payload) {
    const key = svcKey(svc.namespace, svc.name);
    if (state.inFlight.has(key) || !svc.can_toggle) {
      return;
    }

    state.inFlight.add(key);
    showError("");
    renderTable();

    try {
      const updated = await apiFetch(
        `/api/v1/services/${encodeURIComponent(svc.namespace)}/${encodeURIComponent(svc.name)}/annotations`,
        {
          method: "PATCH",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(payload),
        }
      );
      upsertService(updated);
      state.expandedSettings.delete(key);
      if (updated.tailscale_enabled && updated.sync_state === "pending") {
        schedulePoll(updated.namespace, updated.name, true);
      }
    } catch (err) {
      showError(err.message || "Failed to update Tailscale annotations");
    } finally {
      state.inFlight.delete(key);
      renderTable();
    }
  }

  function renderSettingsRow(svc, isBusy) {
    const tr = document.createElement("tr");
    tr.className = "settings-drawer-row";
    const td = document.createElement("td");
    td.colSpan = 5;

    const form = document.createElement("form");
    form.className = "settings-form";

    function makeField(labelText, placeholder, initialValue, listId) {
      const label = document.createElement("label");
      label.className = "settings-field";
      const title = document.createElement("span");
      title.textContent = labelText;
      const input = document.createElement("input");
      input.type = "text";
      input.placeholder = placeholder;
      input.value = initialValue || "";
      if (listId) {
        input.setAttribute("list", listId);
      }
      input.disabled = isBusy;
      label.append(title, input);
      return { label, input };
    }

    const hostField = makeField(
      "MagicDNS Hostname",
      "e.g. grafana",
      svc.tailscale_hostname,
      null
    );
    const groupField = makeField(
      "ProxyGroup",
      "e.g. ingress-proxies",
      svc.proxy_group,
      "proxy-group-options"
    );
    const classField = makeField(
      "ProxyClass",
      "e.g. prod-proxies",
      svc.proxy_class,
      "proxy-class-options"
    );

    const actions = document.createElement("div");
    actions.className = "settings-actions";

    const saveBtn = document.createElement("button");
    saveBtn.type = "submit";
    saveBtn.className = "btn btn-small";
    saveBtn.textContent = isBusy ? "Saving..." : "Save";
    saveBtn.disabled = isBusy;

    const clearBtn = document.createElement("button");
    clearBtn.type = "button";
    clearBtn.className = "btn btn-small";
    clearBtn.textContent = "Clear";
    clearBtn.disabled = isBusy;
    clearBtn.addEventListener("click", () => {
      onSaveAnnotations(svc, {
        hostname: null,
        proxy_group: null,
        proxy_class: null,
      });
    });

    const cancelBtn = document.createElement("button");
    cancelBtn.type = "button";
    cancelBtn.className = "btn btn-small";
    cancelBtn.textContent = "Close";
    cancelBtn.disabled = isBusy;
    cancelBtn.addEventListener("click", () => {
      state.expandedSettings.delete(svcKey(svc.namespace, svc.name));
      renderTable();
    });

    actions.append(saveBtn, clearBtn, cancelBtn);
    form.append(hostField.label, groupField.label, classField.label, actions);

    form.addEventListener("submit", (event) => {
      event.preventDefault();
      onSaveAnnotations(svc, {
        hostname: hostField.input.value.trim() || null,
        proxy_group: groupField.input.value.trim() || null,
        proxy_class: classField.input.value.trim() || null,
      });
    });

    td.appendChild(form);
    tr.appendChild(td);
    return tr;
  }

  function createBadge(text, className) {
    const span = document.createElement("span");
    span.className = `badge ${className}`;
    span.textContent = text;
    return span;
  }

  function renderSyncCell(svc) {
    const wrap = document.createElement("div");
    wrap.className = "sync-row";
    const key = svcKey(svc.namespace, svc.name);
    const poller = state.pollers.get(key);

    if (svc.sync_state === "conflict") {
      wrap.appendChild(
        createBadge(
          GUARD_LABELS[svc.guard_reason] || "LoadBalancer conflict",
          "badge-warn"
        )
      );
      return wrap;
    }

    if (svc.sync_state === "disabled") {
      const span = document.createElement("span");
      span.className = "muted-text";
      span.textContent = "Not exposed";
      wrap.appendChild(span);
      return wrap;
    }

    if (svc.sync_state === "pending") {
      const row = document.createElement("div");
      if (poller && poller.timedOut) {
        row.appendChild(
          createBadge("Still waiting on tailscale-operator", "badge-warn")
        );
        const retryBtn = document.createElement("button");
        retryBtn.type = "button";
        retryBtn.className = "btn btn-small";
        retryBtn.textContent = "Check again";
        retryBtn.addEventListener("click", () => {
          schedulePoll(svc.namespace, svc.name, true);
          renderTable();
        });
        wrap.appendChild(row);
        wrap.appendChild(retryBtn);
      } else {
        const spinner = document.createElement("span");
        spinner.className = "spinner";
        const badge = createBadge("Syncing with tailscale-operator...", "badge-pending");
        row.appendChild(spinner);
        row.appendChild(badge);
        wrap.appendChild(row);
      }
      return wrap;
    }

    // ready
    wrap.appendChild(createBadge("Ready", "badge-ready"));
    for (const ext of svc.external_urls) {
      const item = document.createElement("div");
      item.className = "url-item";

      if (ext.clickable) {
        const link = document.createElement("a");
        link.href = ext.url;
        link.target = "_blank";
        link.rel = "noopener noreferrer";
        link.textContent = ext.url;
        item.appendChild(link);
      } else {
        const code = document.createElement("code");
        code.textContent = ext.url;
        item.appendChild(code);
      }

      const copyBtn = document.createElement("button");
      copyBtn.type = "button";
      copyBtn.className = "btn btn-small";
      copyBtn.textContent = "Copy";
      copyBtn.addEventListener("click", async () => {
        try {
          await navigator.clipboard.writeText(ext.url);
          copyBtn.textContent = "Copied!";
          setTimeout(() => {
            copyBtn.textContent = "Copy";
          }, 1500);
        } catch {
          copyBtn.textContent = "Copy failed";
        }
      });
      item.appendChild(copyBtn);
      wrap.appendChild(item);
    }
    return wrap;
  }

  function renderTable() {
    const rows = filteredServices();
    clearNode(els.tbody);

    if (rows.length === 0) {
      const tr = document.createElement("tr");
      const td = document.createElement("td");
      td.colSpan = 5;
      td.className = "empty-cell";
      td.textContent = "No matching Services visible.";
      tr.appendChild(td);
      els.tbody.appendChild(tr);
      return;
    }

    for (const svc of rows) {
      const key = svcKey(svc.namespace, svc.name);
      const isBusy = state.inFlight.has(key);
      const tr = document.createElement("tr");

      // 1. Identity
      const tdId = document.createElement("td");
      const nsDiv = document.createElement("div");
      nsDiv.className = "svc-ns";
      nsDiv.textContent = svc.namespace;
      const nameDiv = document.createElement("div");
      nameDiv.className = "svc-name";
      nameDiv.textContent = svc.name;
      const ipDiv = document.createElement("div");
      ipDiv.className = "muted-text";
      ipDiv.textContent = svc.cluster_ip ? `ClusterIP: ${svc.cluster_ip}` : "No ClusterIP";
      tdId.append(nsDiv, nameDiv, ipDiv);

      // 2. Type & Class
      const tdType = document.createElement("td");
      const typeWrap = document.createElement("div");
      typeWrap.className = "chip-list";
      typeWrap.appendChild(createBadge(svc.service_type, "badge-muted"));
      if (svc.load_balancer_class) {
        typeWrap.appendChild(
          createBadge(
            `class: ${svc.load_balancer_class}`,
            svc.tailscale_enabled ? "badge-info" : "badge-warn"
          )
        );
      }
      if (svc.tailscale_hostname) {
        typeWrap.appendChild(
          createBadge(`host: ${svc.tailscale_hostname}`, "badge-info")
        );
      }
      if (svc.proxy_group) {
        typeWrap.appendChild(
          createBadge(`group: ${svc.proxy_group}`, "badge-muted")
        );
      }
      if (svc.proxy_class) {
        typeWrap.appendChild(
          createBadge(`proxy-class: ${svc.proxy_class}`, "badge-muted")
        );
      }
      if (svc.previous_type) {
        const prev = document.createElement("div");
        prev.className = "muted-text";
        prev.textContent = `Reverts to: ${svc.previous_type}`;
        tdType.append(typeWrap, prev);
      } else {
        tdType.appendChild(typeWrap);
      }

      // 3. Ports
      const tdPorts = document.createElement("td");
      const portWrap = document.createElement("div");
      portWrap.className = "chip-list";
      if (svc.ports.length === 0) {
        const none = document.createElement("span");
        none.className = "muted-text";
        none.textContent = "None";
        portWrap.appendChild(none);
      } else {
        for (const p of svc.ports) {
          const chip = document.createElement("span");
          chip.className = "chip";
          chip.textContent = `${p.port}/${p.protocol}`;
          portWrap.appendChild(chip);
        }
      }
      tdPorts.appendChild(portWrap);

      // 4. Tailscale Toggle Switch
      const tdToggle = document.createElement("td");
      const toggleWrap = document.createElement("div");
      toggleWrap.className = "switch-wrap";
      const switchBtn = document.createElement("button");
      switchBtn.type = "button";
      switchBtn.className = "switch-btn";
      switchBtn.setAttribute("role", "switch");
      switchBtn.setAttribute("aria-checked", svc.tailscale_enabled ? "true" : "false");
      switchBtn.setAttribute(
        "aria-label",
        `Toggle Tailscale LoadBalancer for ${svc.namespace}/${svc.name}`
      );
      switchBtn.disabled = !svc.can_toggle || isBusy;
      if (!svc.can_toggle && svc.guard_reason) {
        switchBtn.title = GUARD_LABELS[svc.guard_reason] || svc.guard_reason;
      }
      switchBtn.addEventListener("click", () => onToggleSwitch(svc));
      toggleWrap.appendChild(switchBtn);

      if (svc.can_toggle) {
        const settingsBtn = document.createElement("button");
        settingsBtn.type = "button";
        settingsBtn.className = "btn btn-small";
        const isOpen = state.expandedSettings.has(key);
        settingsBtn.textContent = isOpen ? "Hide Settings" : "Settings";
        settingsBtn.disabled = isBusy;
        settingsBtn.addEventListener("click", () => {
          if (state.expandedSettings.has(key)) {
            state.expandedSettings.delete(key);
          } else {
            state.expandedSettings.add(key);
          }
          renderTable();
        });
        toggleWrap.appendChild(settingsBtn);
      }

      if (isBusy) {
        const busyText = document.createElement("span");
        busyText.className = "muted-text";
        busyText.textContent = "Updating...";
        toggleWrap.appendChild(busyText);
      } else if (!svc.can_toggle && svc.guard_reason) {
        const guardText = document.createElement("span");
        guardText.className = "muted-text";
        guardText.textContent = GUARD_LABELS[svc.guard_reason] || svc.guard_reason;
        toggleWrap.appendChild(guardText);
      }
      tdToggle.appendChild(toggleWrap);

      // 5. External URL & Sync Status
      const tdSync = document.createElement("td");
      tdSync.appendChild(renderSyncCell(svc));

      tr.append(tdId, tdType, tdPorts, tdToggle, tdSync);
      els.tbody.appendChild(tr);
      if (svc.can_toggle && state.expandedSettings.has(key)) {
        els.tbody.appendChild(renderSettingsRow(svc, isBusy));
      }
    }
  }

  async function refreshServices() {
    els.refreshBtn.disabled = true;
    showError("");
    try {
      const data = await apiFetch("/api/v1/services");
      state.services = data.services || [];

      if (data.discovery_scope === "cluster") {
        els.discoveryScope.textContent = "Cluster-wide";
        els.discoveryScope.className = "badge badge-ready";
      } else {
        const nsList = (data.namespaces || []).join(", ");
        els.discoveryScope.textContent = nsList
          ? `Namespaced: ${nsList}`
          : "Namespaced";
        els.discoveryScope.className = "badge badge-info";
      }

      showWarnings(data.warnings || []);
      els.lastUpdated.textContent = `Updated ${new Date().toLocaleTimeString()}`;
      updateNamespaceOptions();
      syncPollersWithServices();
      renderTable();
    } catch (err) {
      showError(err.message || "Failed to fetch Services");
    } finally {
      els.refreshBtn.disabled = false;
    }
  }

  function switchTab(tab) {
    state.activeTab = tab;
    const isServices = tab === "services";
    const isIngresses = tab === "ingresses";
    const isConnectors = tab === "connectors";

    els.servicesView.classList.toggle("hidden", !isServices);
    els.ingressesView.classList.toggle("hidden", !isIngresses);
    els.connectorsView.classList.toggle("hidden", !isConnectors);

    els.tabServices.classList.toggle("active", isServices);
    els.tabServices.setAttribute("aria-selected", isServices ? "true" : "false");
    els.tabIngresses.classList.toggle("active", isIngresses);
    els.tabIngresses.setAttribute("aria-selected", isIngresses ? "true" : "false");
    els.tabConnectors.classList.toggle("active", isConnectors);
    els.tabConnectors.setAttribute("aria-selected", isConnectors ? "true" : "false");

    if (isIngresses) {
      refreshIngresses();
    } else if (isConnectors) {
      refreshConnectors();
    }
  }

  async function patchFunnel(ing, enabled, confirmPublic) {
    const key = `ingress:${svcKey(ing.namespace, ing.name)}`;
    if (state.inFlight.has(key) || !ing.can_toggle_funnel) {
      return;
    }

    state.inFlight.add(key);
    showError("");
    renderIngressesTable();

    try {
      const updated = await apiFetch(
        `/api/v1/ingresses/${encodeURIComponent(ing.namespace)}/${encodeURIComponent(ing.name)}/funnel`,
        {
          method: "PATCH",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            enabled,
            confirm_public_exposure: confirmPublic,
          }),
        }
      );
      const idx = state.ingresses.findIndex(
        (i) => i.namespace === updated.namespace && i.name === updated.name
      );
      if (idx >= 0) {
        state.ingresses[idx] = updated;
      }
    } catch (err) {
      showError(err.message || "Failed to toggle Tailscale Funnel");
    } finally {
      state.inFlight.delete(key);
      renderIngressesTable();
    }
  }

  function requestFunnelToggle(ing) {
    if (!ing.funnel_enabled) {
      state.pendingFunnelTarget = ing;
      els.funnelDialogBody.textContent = `Enabling Tailscale Funnel exposes ${ing.namespace}/${ing.name} to the public internet.`;
      if (typeof els.funnelDialog.showModal === "function") {
        els.funnelDialog.showModal();
      }
    } else {
      openDeactivateDialog({
        title: "Disable Public Tailscale Funnel?",
        body: `Disabling Tailscale Funnel for ${ing.namespace}/${ing.name} removes public internet access while keeping private tailnet Ingress intact.`,
        confirmLabel: "Disable Funnel",
        onConfirm: () => patchFunnel(ing, false, false),
      });
    }
  }

  function renderIngressesTable() {
    clearNode(els.ingressesTbody);
    if (state.ingresses.length === 0) {
      const tr = document.createElement("tr");
      const td = document.createElement("td");
      td.colSpan = 4;
      td.className = "empty-cell";
      td.textContent = "No Tailscale Ingresses visible.";
      tr.appendChild(td);
      els.ingressesTbody.appendChild(tr);
      return;
    }

    for (const ing of state.ingresses) {
      const key = `ingress:${svcKey(ing.namespace, ing.name)}`;
      const isBusy = state.inFlight.has(key);
      const tr = document.createElement("tr");

      const tdId = document.createElement("td");
      const nsDiv = document.createElement("div");
      nsDiv.className = "svc-ns";
      nsDiv.textContent = ing.namespace;
      const nameDiv = document.createElement("div");
      nameDiv.className = "svc-name";
      nameDiv.textContent = ing.name;
      tdId.append(nsDiv, nameDiv);

      const tdHosts = document.createElement("td");
      const chipWrap = document.createElement("div");
      chipWrap.className = "chip-list";
      chipWrap.appendChild(
        createBadge(
          ing.ingress_class_name || "default",
          ing.tailscale_managed ? "badge-info" : "badge-muted"
        )
      );
      for (const host of ing.tls_hosts || []) {
        const chip = document.createElement("span");
        chip.className = "chip";
        chip.textContent = host;
        chipWrap.appendChild(chip);
      }
      tdHosts.appendChild(chipWrap);

      const tdFunnel = document.createElement("td");
      const switchBtn = document.createElement("button");
      switchBtn.type = "button";
      switchBtn.className = "switch-btn";
      switchBtn.setAttribute("role", "switch");
      switchBtn.setAttribute("aria-checked", ing.funnel_enabled ? "true" : "false");
      switchBtn.setAttribute(
        "aria-label",
        `Toggle public Tailscale Funnel for ${ing.namespace}/${ing.name}`
      );
      switchBtn.disabled = !ing.can_toggle_funnel || isBusy;
      switchBtn.addEventListener("click", () => requestFunnelToggle(ing));
      tdFunnel.appendChild(switchBtn);

      const tdUrls = document.createElement("td");
      const syncWrap = document.createElement("div");
      syncWrap.className = "sync-row";
      if (ing.sync_state === "ready") {
        syncWrap.appendChild(
          createBadge(ing.funnel_enabled ? "Public Funnel Ready" : "Tailnet Ready", "badge-ready")
        );
        for (const url of ing.external_urls || []) {
          const item = document.createElement("div");
          item.className = "url-item";
          const link = document.createElement("a");
          link.href = url;
          link.target = "_blank";
          link.rel = "noopener noreferrer";
          link.textContent = url;
          item.appendChild(link);
          syncWrap.appendChild(item);
        }
      } else if (ing.sync_state === "pending") {
        syncWrap.appendChild(createBadge("Syncing...", "badge-pending"));
      } else {
        syncWrap.appendChild(createBadge("Not Tailscale-managed", "badge-muted"));
      }
      tdUrls.appendChild(syncWrap);

      tr.append(tdId, tdHosts, tdFunnel, tdUrls);
      els.ingressesTbody.appendChild(tr);
    }
  }

  async function refreshIngresses() {
    if (!state.config.capabilities || !state.config.capabilities.ingress) {
      return;
    }
    els.refreshIngressesBtn.disabled = true;
    showError("");
    try {
      const data = await apiFetch("/api/v1/ingresses");
      state.ingresses = data.ingresses || [];
      renderIngressesTable();
    } catch (err) {
      showError(err.message || "Failed to fetch Ingresses");
    } finally {
      els.refreshIngressesBtn.disabled = false;
    }
  }

  function populateCrdDatalist(datalistEl, items, labelFn) {
    clearNode(datalistEl);
    for (const item of items) {
      const opt = document.createElement("option");
      opt.value = item.name;
      opt.label = labelFn(item);
      datalistEl.appendChild(opt);
    }
  }

  function renderConnectorsTable() {
    clearNode(els.connectorsTbody);
    if (state.connectors.length === 0) {
      const tr = document.createElement("tr");
      const td = document.createElement("td");
      td.colSpan = 4;
      td.className = "empty-cell";
      td.textContent = "No Connectors discovered.";
      tr.appendChild(td);
      els.connectorsTbody.appendChild(tr);
      return;
    }

    for (const conn of state.connectors) {
      const tr = document.createElement("tr");

      const tdName = document.createElement("td");
      const nameDiv = document.createElement("div");
      nameDiv.className = "svc-name";
      nameDiv.textContent = conn.name;
      tdName.appendChild(nameDiv);
      if (conn.hostname) {
        const hostDiv = document.createElement("div");
        hostDiv.className = "muted-text";
        hostDiv.textContent = conn.hostname;
        tdName.appendChild(hostDiv);
      }

      const tdRoles = document.createElement("td");
      const roleWrap = document.createElement("div");
      roleWrap.className = "chip-list";
      if (conn.subnet_routes && conn.subnet_routes.length > 0) {
        roleWrap.appendChild(createBadge("Subnet Router", "badge-info"));
      }
      if (conn.is_exit_node) {
        roleWrap.appendChild(createBadge("Exit Node", "badge-info"));
      }
      if (conn.app_connector_routes && conn.app_connector_routes.length > 0) {
        roleWrap.appendChild(createBadge("App Connector", "badge-info"));
      }
      if (roleWrap.childElementCount === 0) {
        roleWrap.appendChild(createBadge("Connector", "badge-muted"));
      }
      tdRoles.appendChild(roleWrap);

      const tdRoutes = document.createElement("td");
      const routeWrap = document.createElement("div");
      routeWrap.className = "chip-list";
      const allRoutes = [
        ...(conn.subnet_routes || []),
        ...(conn.app_connector_routes || []),
      ];
      if (allRoutes.length === 0) {
        const none = document.createElement("span");
        none.className = "muted-text";
        none.textContent = conn.is_exit_node ? "0.0.0.0/0, ::/0" : "None";
        routeWrap.appendChild(none);
      } else {
        for (const r of allRoutes) {
          const chip = document.createElement("span");
          chip.className = "chip";
          chip.textContent = r;
          routeWrap.appendChild(chip);
        }
      }
      tdRoutes.appendChild(routeWrap);

      const tdStatus = document.createElement("td");
      const statusWrap = document.createElement("div");
      statusWrap.className = "sync-row";
      statusWrap.appendChild(
        createBadge(
          conn.ready ? "Ready" : "Not Ready",
          conn.ready ? "badge-ready" : "badge-warn"
        )
      );
      for (const ip of conn.tailnet_ips || []) {
        const chip = document.createElement("span");
        chip.className = "chip";
        chip.textContent = ip;
        statusWrap.appendChild(chip);
      }
      tdStatus.appendChild(statusWrap);

      tr.append(tdName, tdRoles, tdRoutes, tdStatus);
      els.connectorsTbody.appendChild(tr);
    }
  }

  async function refreshCrds() {
    if (!state.config.capabilities || !state.config.capabilities.crds) {
      return;
    }
    try {
      const [pg, pc, conn] = await Promise.all([
        apiFetch("/api/v1/tailscale/proxy-groups"),
        apiFetch("/api/v1/tailscale/proxy-classes"),
        apiFetch("/api/v1/tailscale/connectors"),
      ]);
      if (pg.available) {
        state.proxyGroups = pg.items || [];
        populateCrdDatalist(
          els.proxyGroupOptions,
          state.proxyGroups,
          (g) => `${g.group_type} (${g.ready_replicas}/${g.replicas} ready)`
        );
      }
      if (pc.available) {
        state.proxyClasses = pc.items || [];
        populateCrdDatalist(
          els.proxyClassOptions,
          state.proxyClasses,
          (c) => (c.ready ? "Ready" : "Not ready")
        );
      }
      if (conn.available) {
        state.connectors = conn.items || [];
        els.tabConnectors.classList.remove("hidden");
        renderConnectorsTable();
      }
    } catch {
      // CRD discovery degrades gracefully without disrupting Services
    }
  }

  async function refreshConnectors() {
    if (!state.config.capabilities || !state.config.capabilities.crds) {
      return;
    }
    els.refreshConnectorsBtn.disabled = true;
    showError("");
    try {
      const conn = await apiFetch("/api/v1/tailscale/connectors");
      if (conn.available) {
        state.connectors = conn.items || [];
        renderConnectorsTable();
      }
    } catch (err) {
      showError(err.message || "Failed to fetch Connectors");
    } finally {
      els.refreshConnectorsBtn.disabled = false;
    }
  }

  async function init() {
    els.searchInput.addEventListener("input", renderTable);
    els.namespaceFilter.addEventListener("change", renderTable);
    els.tailscaleOnly.addEventListener("change", renderTable);
    els.refreshBtn.addEventListener("click", refreshServices);
    els.refreshIngressesBtn.addEventListener("click", refreshIngresses);
    els.refreshConnectorsBtn.addEventListener("click", refreshConnectors);
    els.tabServices.addEventListener("click", () => switchTab("services"));
    els.tabIngresses.addEventListener("click", () => switchTab("ingresses"));
    els.tabConnectors.addEventListener("click", () => switchTab("connectors"));

    els.funnelCancelBtn.addEventListener("click", () => {
      state.pendingFunnelTarget = null;
      els.funnelDialog.close();
    });
    els.funnelConfirmBtn.addEventListener("click", () => {
      const target = state.pendingFunnelTarget;
      state.pendingFunnelTarget = null;
      els.funnelDialog.close();
      if (target) {
        patchFunnel(target, true, true);
      }
    });

    els.deactivateCancelBtn.addEventListener("click", () => {
      state.pendingDeactivateAction = null;
      els.deactivateDialog.close();
    });
    els.deactivateDialog.addEventListener("cancel", () => {
      state.pendingDeactivateAction = null;
    });
    els.deactivateConfirmBtn.addEventListener("click", () => {
      const action = state.pendingDeactivateAction;
      state.pendingDeactivateAction = null;
      els.deactivateDialog.close();
      if (action) {
        action();
      }
    });

    try {
      const cfg = await apiFetch("/api/v1/config");
      state.config = cfg;
      if (cfg.capabilities && cfg.capabilities.ingress) {
        els.tabIngresses.classList.remove("hidden");
      }
      if (cfg.capabilities && cfg.capabilities.crds) {
        refreshCrds();
      }
    } catch {
      // Fallback to defaults if config endpoint is momentarily unreachable
    }
    await refreshServices();
    connectEventStream();
  }

  init();
})();
