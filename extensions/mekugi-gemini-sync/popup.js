import {
  hasRequiredGoogleSession,
  hashAuthCookies,
  loadConfig,
  originFromUrl,
  readGoogleCookies,
  resolveStoreId,
  saveConfig,
} from "./shared.js";

const googleStatusEl = document.getElementById("google-status");
const mekugiStatusEl = document.getElementById("mekugi-status");
const pickerEl = document.getElementById("account-picker");
const accountListEl = document.getElementById("account-list");
const toggleAllBtn = document.getElementById("toggle-all-btn");
const alertEl = document.getElementById("alert");
const resultsEl = document.getElementById("results");
const syncBtn = document.getElementById("sync-btn");
const copyBtn = document.getElementById("copy-btn");
const autoSyncEnabledEl = document.getElementById("autosync-enabled");
const autoSyncIntervalEl = document.getElementById("autosync-interval");
const autoSyncMetaEl = document.getElementById("autosync-meta");

let cachedCookies = [];
let activeTabId = null;
let activeTabOrigin = "";
let activeStoreId = undefined;
let mekugiTargets = [];
let discoveredAccounts = [];
const selectedAuthUsers = new Set();
let isMekugiTab = false;
let currentConfig = null;

function setPill(el, text, tone) {
  el.textContent = text;
  el.className = "pill " + tone;
}

function showAlert(message, tone = "err") {
  alertEl.textContent = message;
  alertEl.className = tone === "ok" ? "alert ok" : "alert";
  alertEl.hidden = false;
}

function clearAlert() {
  alertEl.hidden = true;
  alertEl.textContent = "";
}

function firstMatch(text, re) {
  const m = text.match(re);
  return m?.[1] || "";
}

function hasInt(arr, target) {
  return Array.isArray(arr) && arr.some((x) => typeof x === "number" && Math.trunc(x) === target);
}

function extractBatchRpcPayload(body, rpcId) {
  const cleaned = body.replace(/^\)\]\}'\s*/, "");
  for (const line of cleaned.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("[")) continue;
    try {
      const outer = JSON.parse(trimmed);
      if (!Array.isArray(outer)) continue;
      for (const item of outer) {
        if (Array.isArray(item) && item[0] === "wrb.fr" && item[1] === rpcId && typeof item[2] === "string") {
          return JSON.parse(item[2]);
        }
      }
    } catch {
      continue;
    }
  }
  return null;
}

function parseTierAndModels(payload) {
  const attrs = Array.isArray(payload?.[16]) ? payload[16] : [];
  const caps = Array.isArray(payload?.[17]) ? payload[17] : [];
  let tierCode = 1;
  if (hasInt(attrs, 16) || hasInt(caps, 106)) tierCode = 3;
  else if (hasInt(caps, 198)) tierCode = 6;
  else if (hasInt(attrs, 8) || (hasInt(caps, 19) && !hasInt(caps, 106))) tierCode = 2;
  else if (hasInt(caps, 115)) tierCode = 4;
  let enterpriseTier = 0;
  if (hasInt(attrs, 21)) enterpriseTier = 1;
  else if (hasInt(attrs, 22)) enterpriseTier = 2;

  const isFree = tierCode <= 1 && enterpriseTier === 0;
  const tierLabel = isFree
    ? "Free"
    : tierCode === 3
      ? "Ultra"
      : tierCode === 2
        ? "Pro"
        : enterpriseTier !== 0
          ? "Enterprise"
          : "Paid";

  const rows = Array.isArray(payload?.[15]) ? payload[15] : [];
  const models = [];
  for (const row of rows) {
    if (!Array.isArray(row)) continue;
    const shortName = typeof row[1] === "string" ? row[1].trim() : "";
    const title = (typeof row[11] === "string" && row[11].trim()) || (typeof row[19] === "string" && row[19].trim()) || "";
    const subtitle = typeof row[12] === "string" ? row[12].trim() : "";
    const name = shortName || subtitle || title;
    if (name && !models.includes(name)) models.push(name);
  }
  return { tierCode, enterpriseTier, isFree, tierLabel, models };
}

async function discoverBrowserAccounts(maxSlots = 10) {
  const seen = new Set();
  const accounts = [];
  let consecutiveMisses = 0;

  for (let authUser = 0; authUser < maxSlots; authUser++) {
    const prefix = authUser === 0 ? "" : `/u/${authUser}`;
    let html = "";
    try {
      const resp = await fetch(`https://gemini.google.com${prefix}/app`, {
        method: "GET",
        credentials: "include",
        cache: "no-store",
      });
      if (!resp.ok) {
        consecutiveMisses += 1;
        if (accounts.length > 0 || consecutiveMisses >= 2) break;
        continue;
      }
      html = await resp.text();
    } catch {
      consecutiveMisses += 1;
      if (accounts.length > 0 || consecutiveMisses >= 2) break;
      continue;
    }

    const snlM0e = firstMatch(html, /"SNlM0e":"([^"]+)"/);
    const email = firstMatch(html, /"oPEP7c":"([^"]+)"/);
    const bl = firstMatch(html, /"cfb2h":"([^"]+)"/);
    const fSid = firstMatch(html, /"FdrFJe":"([^"]+)"/);
    const lang = firstMatch(html, /"TuX5cc":"([^"]+)"/) || "en";

    if (!snlM0e || !email) {
      consecutiveMisses += 1;
      if (accounts.length > 0 || consecutiveMisses >= 2) break;
      continue;
    }
    consecutiveMisses = 0;
    const normalized = email.trim().toLowerCase();
    if (seen.has(normalized)) break;
    seen.add(normalized);

    let tierInfo = { tierCode: 2, enterpriseTier: 0, isFree: false, tierLabel: "", models: [] };
    if (bl && fSid) {
      try {
        const rpcUrl = `https://gemini.google.com${prefix}/_/BardChatUi/data/batchexecute?` +
          new URLSearchParams({ rpcids: "otAQ7b", bl, "f.sid": fSid, hl: lang, rt: "c" }).toString();
        const form = new URLSearchParams({
          "f.req": JSON.stringify([[["otAQ7b", JSON.stringify([]), null, "generic"]]]),
          at: snlM0e,
        }).toString();
        const rpcResp = await fetch(rpcUrl, {
          method: "POST",
          credentials: "include",
          headers: {
            "content-type": "application/x-www-form-urlencoded;charset=utf-8",
            "x-same-domain": "1",
          },
          body: form,
        });
        if (rpcResp.ok) {
          const payload = extractBatchRpcPayload(await rpcResp.text(), "otAQ7b");
          if (Array.isArray(payload)) {
            tierInfo = parseTierAndModels(payload);
          }
        }
      } catch {
        // Leave tierInfo unknown; backend will still enforce free-plan exclusion.
      }
    }

    accounts.push({
      authUser,
      id: normalized,
      email: email.trim(),
      ...tierInfo,
    });
  }
  return accounts;
}

function updateSyncButtonState() {
  const selectable = discoveredAccounts.filter((a) => !a.isFree);
  const chosenCount = selectable.filter((a) => selectedAuthUsers.has(a.authUser)).length;
  const ready =
    hasRequiredGoogleSession(cachedCookies) &&
    isMekugiTab &&
    mekugiTargets.length > 0 &&
    (discoveredAccounts.length === 0 || chosenCount > 0);
  syncBtn.disabled = !ready;

  if (discoveredAccounts.length > 0) {
    syncBtn.textContent =
      chosenCount > 0
        ? `Sync selected (${chosenCount})`
        : "Select a paid account to sync";
    const allSelected = selectable.length > 0 && chosenCount === selectable.length;
    toggleAllBtn.textContent = allSelected ? "Clear all" : "Select all";
    toggleAllBtn.hidden = selectable.length <= 1;
  } else {
    syncBtn.textContent = "Sync selected accounts";
    toggleAllBtn.hidden = true;
  }
}

function renderAccountPicker() {
  accountListEl.replaceChildren();
  if (!discoveredAccounts.length) {
    pickerEl.hidden = true;
    updateSyncButtonState();
    return;
  }

  for (const acc of discoveredAccounts) {
    const row = document.createElement("label");
    row.className = acc.isFree ? "picker-row disabled" : "picker-row";

    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.disabled = acc.isFree;
    cb.checked = !acc.isFree && selectedAuthUsers.has(acc.authUser);
    cb.addEventListener("change", () => {
      if (cb.checked) selectedAuthUsers.add(acc.authUser);
      else selectedAuthUsers.delete(acc.authUser);
      updateSyncButtonState();
    });
    row.appendChild(cb);

    const body = document.createElement("div");
    body.className = "picker-body";

    const head = document.createElement("div");
    head.className = "account-head";

    const emailEl = document.createElement("span");
    emailEl.className = "account-email";
    emailEl.textContent = acc.email;
    head.appendChild(emailEl);

    if (acc.isFree) {
      const badge = document.createElement("span");
      badge.className = "badge-free";
      badge.textContent = "Free · excluded";
      head.appendChild(badge);
    } else if (acc.tierLabel) {
      const badge = document.createElement("span");
      badge.className = "badge-default";
      badge.textContent = acc.tierLabel;
      head.appendChild(badge);
    }
    body.appendChild(head);

    const metaParts = [`/u/${acc.authUser}`];
    if (acc.models.length > 0) metaParts.push(acc.models.join(", "));
    const meta = document.createElement("div");
    meta.className = "account-meta";
    meta.textContent = metaParts.join(" · ");
    body.appendChild(meta);

    row.appendChild(body);
    accountListEl.appendChild(row);
  }

  pickerEl.hidden = false;
  updateSyncButtonState();
}

toggleAllBtn.addEventListener("click", () => {
  const selectable = discoveredAccounts.filter((a) => !a.isFree);
  const allSelected = selectable.length > 0 && selectable.every((a) => selectedAuthUsers.has(a.authUser));
  selectedAuthUsers.clear();
  if (!allSelected) {
    for (const a of selectable) selectedAuthUsers.add(a.authUser);
  }
  renderAccountPicker();
});

function formatAge(ts) {
  if (!ts) return "";
  const sec = Math.max(0, Math.round((Date.now() - ts) / 1000));
  if (sec < 60) return "just now";
  const min = Math.round(sec / 60);
  if (min < 60) return `${min}m ago`;
  const hr = Math.round(min / 60);
  return `${hr}h ago`;
}

async function renderAutoSyncStatus() {
  const cfg = currentConfig ?? (await loadConfig());
  currentConfig = cfg;
  autoSyncEnabledEl.checked = Boolean(cfg.autoSyncEnabled);
  autoSyncIntervalEl.value = String(cfg.intervalMinutes || 15);
  autoSyncIntervalEl.disabled = !cfg.autoSyncEnabled;

  if (!cfg.autoSyncEnabled) {
    autoSyncMetaEl.textContent = "Disabled (manual sync only)";
    return;
  }
  if (activeTabOrigin && isMekugiTab) {
    const granted = await chrome.permissions
      .contains({ origins: [`${activeTabOrigin}/*`] })
      .catch(() => false);
    if (!granted) {
      autoSyncMetaEl.textContent = "Click Sync once to allow background sync for this tab";
      return;
    }
  }
  if (cfg.lastSyncAt && cfg.lastSyncOk) {
    const detail = cfg.lastSyncSummary ? ` · ${cfg.lastSyncSummary}` : "";
    autoSyncMetaEl.textContent = `Last synced ${formatAge(cfg.lastSyncAt)}${detail}`;
  } else if (cfg.lastSyncAt && cfg.lastSyncOk === false && cfg.lastSyncError) {
    autoSyncMetaEl.textContent = `Last auto-sync failed (${formatAge(cfg.lastSyncAt)}): ${cfg.lastSyncError}`;
  } else if (cfg.origins.length > 0) {
    autoSyncMetaEl.textContent = `Watching ${cfg.origins.length} Mekugi origin${cfg.origins.length === 1 ? "" : "s"} on cookie rotation`;
  } else {
    autoSyncMetaEl.textContent = "Sync once on a Mekugi WebUI tab to enable";
  }
}

async function ensureOriginPermission(origin) {
  if (!origin) return false;
  const pattern = `${origin}/*`;
  const already = await chrome.permissions.contains({ origins: [pattern] }).catch(() => false);
  if (already) return true;
  try {
    return await chrome.permissions.request({ origins: [pattern] });
  } catch {
    return false;
  }
}

function notifyBackgroundConfigUpdated() {
  try {
    void chrome.runtime.sendMessage({ type: "config-updated" }).catch(() => {});
  } catch {
    // Ignore when service worker is unavailable.
  }
}

async function probeActiveTab() {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (!tab?.id) return { tabId: null, origin: "", isMekugi: false, targets: [] };
  const url = tab.url || "";
  const origin = originFromUrl(url);
  if (!origin) {
    return { tabId: tab.id, origin: "", isMekugi: false, targets: [] };
  }
  try {
    const [exec] = await chrome.scripting.executeScript({
      target: { tabId: tab.id },
      world: "MAIN",
      func: () => {
        const bridge = window.mekugiGeminiSync;
        if (!bridge || typeof bridge.status !== "function") {
          return { isMekugi: false, targets: [] };
        }
        const status = bridge.status();
        return {
          isMekugi: true,
          targets: Array.isArray(status?.targets) ? status.targets : [],
        };
      },
    });
    const res = exec?.result ?? { isMekugi: false, targets: [] };
    return { tabId: tab.id, origin, ...res };
  } catch {
    return { tabId: tab.id, origin, isMekugi: false, targets: [] };
  }
}

function renderResults(syncResults) {
  resultsEl.replaceChildren();
  let renderedAny = false;

  for (const target of syncResults) {
    if (!target.ok) {
      showAlert(`${target.machineLabel}: ${target.error || "Sync failed."}`, "err");
      continue;
    }
    for (const acc of target.accounts || []) {
      renderedAny = true;
      const card = document.createElement("div");
      card.className = "account-card";

      const head = document.createElement("div");
      head.className = "account-head";

      const emailEl = document.createElement("span");
      emailEl.className = "account-email";
      emailEl.textContent = acc.email || acc.id;
      head.appendChild(emailEl);

      if (target.defaultAccountId && acc.id === target.defaultAccountId) {
        const badge = document.createElement("span");
        badge.className = "badge-default";
        badge.textContent = "Default (most usage)";
        head.appendChild(badge);
      }
      card.appendChild(head);

      const parts = [];
      if (typeof acc.fiveHourLeft === "number") parts.push(`5h ${acc.fiveHourLeft}% left`);
      if (typeof acc.weeklyLeft === "number") parts.push(`Weekly ${acc.weeklyLeft}% left`);
      if (parts.length) {
        const meta = document.createElement("div");
        meta.className = "account-meta";
        meta.textContent = parts.join(" · ");
        card.appendChild(meta);
      }
      resultsEl.appendChild(card);
    }

    for (const skipped of target.skippedAccounts || []) {
      renderedAny = true;
      const card = document.createElement("div");
      card.className = "account-card";
      const meta = document.createElement("div");
      meta.className = "account-meta";
      meta.textContent = `Skipped ${skipped.email}: ${skipped.reason}`;
      card.appendChild(meta);
      resultsEl.appendChild(card);
    }
  }

  resultsEl.hidden = !renderedAny;
}

async function init() {
  clearAlert();
  const probe = await probeActiveTab();
  activeTabId = probe.tabId;
  activeTabOrigin = probe.origin || "";
  activeStoreId = await resolveStoreId(activeTabId);
  isMekugiTab = Boolean(probe.isMekugi);
  mekugiTargets = probe.targets || [];
  currentConfig = await loadConfig();
  await renderAutoSyncStatus();

  try {
    cachedCookies = await readGoogleCookies(activeStoreId);
    if (hasRequiredGoogleSession(cachedCookies)) {
      setPill(googleStatusEl, `Ready (${cachedCookies.length} cookies)`, "ok");
      copyBtn.disabled = false;
    } else {
      setPill(googleStatusEl, "Sign in at gemini.google.com", "warn");
      copyBtn.disabled = cachedCookies.length === 0;
    }
  } catch (err) {
    setPill(googleStatusEl, "Cookie access error", "err");
    showAlert(err instanceof Error ? err.message : "Could not read Google cookies.");
  }

  if (!probe.isMekugi) {
    setPill(mekugiStatusEl, "Open Mekugi WebUI tab", "warn");
  } else if (mekugiTargets.length === 0) {
    setPill(mekugiStatusEl, "No Gemini agent connected", "warn");
  } else {
    const label =
      mekugiTargets.length === 1
        ? `Mekugi · ${mekugiTargets[0].machineLabel}`
        : `Mekugi · ${mekugiTargets.length} machines`;
    setPill(mekugiStatusEl, label, "ok");
  }

  if (hasRequiredGoogleSession(cachedCookies)) {
    setPill(googleStatusEl, "Scanning accounts…", "muted");
    discoveredAccounts = await discoverBrowserAccounts(10);
    const existingIds = new Set(
      mekugiTargets.flatMap((t) => (t.accounts || []).filter((a) => a.connected).map((a) => (a.id || a.email || "").toLowerCase())),
    );
    selectedAuthUsers.clear();
    const paid = discoveredAccounts.filter((a) => !a.isFree);
    if (existingIds.size > 0 && paid.some((a) => existingIds.has(a.id))) {
      for (const a of paid) {
        if (existingIds.has(a.id)) selectedAuthUsers.add(a.authUser);
      }
    } else {
      for (const a of paid) selectedAuthUsers.add(a.authUser);
    }
    renderAccountPicker();
    if (discoveredAccounts.length > 0) {
      setPill(googleStatusEl, `${paid.length} paid · ${discoveredAccounts.length - paid.length} free`, paid.length > 0 ? "ok" : "warn");
    } else {
      setPill(googleStatusEl, `Ready (${cachedCookies.length} cookies)`, "ok");
    }
  }

  updateSyncButtonState();
}

syncBtn.addEventListener("click", async () => {
  if (!activeTabId || !cachedCookies.length) return;
  clearAlert();
  syncBtn.disabled = true;
  syncBtn.textContent = "Refreshing Google session…";
  try {
    const freshCookies = await readGoogleCookies(activeStoreId);
    if (freshCookies.length > 0) {
      cachedCookies = freshCookies;
    }
    const chosenAuthUsers = discoveredAccounts
      .filter((a) => !a.isFree && selectedAuthUsers.has(a.authUser))
      .map((a) => a.authUser);
    const chosenEmails = discoveredAccounts
      .filter((a) => !a.isFree && selectedAuthUsers.has(a.authUser))
      .map((a) => a.id);

    syncBtn.textContent = "Syncing selected accounts…";
    const [exec] = await chrome.scripting.executeScript({
      target: { tabId: activeTabId },
      world: "MAIN",
      args: [cachedCookies, chosenAuthUsers, chosenEmails],
      func: async (cookies, authUsers, emails) => {
        const bridge = window.mekugiGeminiSync;
        if (!bridge || typeof bridge.syncCookies !== "function") {
          throw new Error("Mekugi WebUI bridge is not available on this tab.");
        }
        return await bridge.syncCookies(cookies, {
          discoverAllAccounts: true,
          ...(authUsers.length > 0 ? { selectedAuthUsers: authUsers } : {}),
          ...(emails.length > 0 ? { selectedEmails: emails } : {}),
        });
      },
    });
    const results = exec?.result?.results ?? [];
    renderResults(results);
    const syncedCount = results
      .filter((r) => r.ok)
      .reduce((acc, r) => acc + (r.accounts?.length ?? 0), 0);
    if (syncedCount > 0) {
      const cfg = currentConfig ?? (await loadConfig());
      const nextOrigins = activeTabOrigin
        ? [...new Set([...cfg.origins, activeTabOrigin])]
        : cfg.origins;
      if (cfg.autoSyncEnabled && activeTabOrigin) {
        await ensureOriginPermission(activeTabOrigin);
      }
      const cookieHash = await hashAuthCookies(cachedCookies);
      currentConfig = await saveConfig({
        origins: nextOrigins,
        selectedAuthUsers: chosenAuthUsers,
        selectedEmails: chosenEmails,
        lastCookieHash: cookieHash,
        lastSyncAt: Date.now(),
        lastSyncOk: true,
        lastSyncSummary: `${syncedCount} account${syncedCount === 1 ? "" : "s"}`,
        lastSyncError: "",
      });
      notifyBackgroundConfigUpdated();
      await renderAutoSyncStatus();
      showAlert(
        `Synced ${syncedCount} Gemini account${syncedCount === 1 ? "" : "s"}. Sidebar usage updated.`,
        "ok",
      );
    }
  } catch (err) {
    showAlert(err instanceof Error ? err.message : "Could not sync Google accounts.");
  } finally {
    updateSyncButtonState();
  }
});

copyBtn.addEventListener("click", async () => {
  if (!cachedCookies.length) return;
  try {
    await navigator.clipboard.writeText(JSON.stringify(cachedCookies, null, 2));
    showAlert(`Copied ${cachedCookies.length} Google cookies as JSON.`, "ok");
  } catch (err) {
    showAlert(err instanceof Error ? err.message : "Could not copy to clipboard.");
  }
});

autoSyncEnabledEl.addEventListener("change", async () => {
  const enabled = autoSyncEnabledEl.checked;
  if (enabled && activeTabOrigin && isMekugiTab) {
    await ensureOriginPermission(activeTabOrigin);
  }
  const cfg = currentConfig ?? (await loadConfig());
  const nextOrigins =
    enabled && activeTabOrigin && isMekugiTab
      ? [...new Set([...cfg.origins, activeTabOrigin])]
      : cfg.origins;
  currentConfig = await saveConfig({
    autoSyncEnabled: enabled,
    origins: nextOrigins,
  });
  notifyBackgroundConfigUpdated();
  await renderAutoSyncStatus();
});

autoSyncIntervalEl.addEventListener("change", async () => {
  const intervalMinutes = Math.max(5, Number(autoSyncIntervalEl.value) || 15);
  currentConfig = await saveConfig({ intervalMinutes });
  notifyBackgroundConfigUpdated();
  await renderAutoSyncStatus();
});

void init();
