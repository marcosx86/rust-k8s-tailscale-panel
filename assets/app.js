(() => {
  "use strict";

  const state = {
    config: {
      load_balancer_class: "tailscale",
      poll_interval_ms: 2000,
      poll_timeout_ms: 120000,
    },
    services: [],
    inFlight: new Set(),
    pollers: new Map(), // key -> { timerId, startedAt, timedOut }
  };

  const els = {
    discoveryScope: document.getElementById("discovery-scope"),
    lastUpdated: document.getElementById("last-updated"),
    warningsBanner: document.getElementById("warnings-banner"),
    errorBanner: document.getElementById("error-banner"),
    searchInput: document.getElementById("search-input"),
    namespaceFilter: document.getElementById("namespace-filter"),
    tailscaleOnly: document.getElementById("tailscale-only"),
    refreshBtn: document.getElementById("refresh-btn"),
    tbody: document.getElementById("services-tbody"),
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
    }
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

  async function onToggleSwitch(svc) {
    const key = svcKey(svc.namespace, svc.name);
    if (state.inFlight.has(key) || !svc.can_toggle) {
      return;
    }

    const nextEnabled = !svc.tailscale_enabled;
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

  async function init() {
    els.searchInput.addEventListener("input", renderTable);
    els.namespaceFilter.addEventListener("change", renderTable);
    els.tailscaleOnly.addEventListener("change", renderTable);
    els.refreshBtn.addEventListener("click", refreshServices);

    try {
      const cfg = await apiFetch("/api/v1/config");
      state.config = cfg;
    } catch {
      // Fallback to defaults if config endpoint is momentarily unreachable
    }
    await refreshServices();
  }

  init();
})();
