import {
  AUTH_COOKIE_NAMES,
  hasRequiredGoogleSession,
  hashAuthCookies,
  loadConfig,
  originFromUrl,
  readGoogleCookies,
  resolveStoreId,
  saveConfig,
} from "./shared.js";

const PERIODIC_ALARM = "mekugi-gemini-periodic-sync";
const DEBOUNCE_ALARM = "mekugi-gemini-cookie-debounce";
const FORCE_RESYNC_AFTER_MS = 60 * 60 * 1000;

let syncInFlight = false;

async function ensurePeriodicAlarm(cfg) {
  const config = cfg ?? (await loadConfig());
  if (!config.autoSyncEnabled) {
    await chrome.alarms.clear(PERIODIC_ALARM);
    return;
  }
  const period = Math.max(5, Number(config.intervalMinutes) || 15);
  const existing = await chrome.alarms.get(PERIODIC_ALARM);
  if (!existing || existing.periodInMinutes !== period) {
    await chrome.alarms.create(PERIODIC_ALARM, {
      delayInMinutes: period,
      periodInMinutes: period,
    });
  }
}

async function syncTab(tabId, cookies, cfg) {
  const [exec] = await chrome.scripting.executeScript({
    target: { tabId },
    world: "MAIN",
    args: [cookies, cfg.selectedAuthUsers, cfg.selectedEmails],
    func: async (cookieList, authUsers, emails) => {
      const bridge = window.mekugiGeminiSync;
      if (!bridge || typeof bridge.syncCookies !== "function") {
        return { skipped: true };
      }
      return await bridge.syncCookies(cookieList, {
        discoverAllAccounts: true,
        ...(Array.isArray(authUsers) && authUsers.length > 0 ? { selectedAuthUsers: authUsers } : {}),
        ...(Array.isArray(emails) && emails.length > 0 ? { selectedEmails: emails } : {}),
      });
    },
  });
  return exec?.result ?? { skipped: true };
}

async function runAutoSync({ force = false } = {}) {
  if (syncInFlight) return { skipped: "in_flight" };
  syncInFlight = true;
  try {
    const cfg = await loadConfig();
    if (!cfg.autoSyncEnabled && !force) return { skipped: "disabled" };
    if (!cfg.origins.length) return { skipped: "no_origins" };

    // Collect open Mekugi tabs across permitted saved origins
    const candidateTabs = [];
    for (const origin of cfg.origins) {
      const pattern = `${origin}/*`;
      const hasPerm = await chrome.permissions.contains({ origins: [pattern] }).catch(() => false);
      if (!hasPerm) continue;
      const tabs = await chrome.tabs.query({ url: pattern }).catch(() => []);
      const readyTab = tabs.find((t) => typeof t.id === "number" && !t.discarded);
      if (readyTab?.id !== undefined) {
        candidateTabs.push({ origin, tabId: readyTab.id });
      }
    }
    if (!candidateTabs.length) return { skipped: "no_open_tabs" };

    const storeId = await resolveStoreId(candidateTabs[0].tabId);
    const cookies = await readGoogleCookies(storeId);
    if (!hasRequiredGoogleSession(cookies)) return { skipped: "no_google_session" };

    const cookieHash = await hashAuthCookies(cookies);
    const ageMs = Date.now() - (cfg.lastSyncAt || 0);
    if (!force && cookieHash === cfg.lastCookieHash && ageMs < FORCE_RESYNC_AFTER_MS) {
      return { skipped: "unchanged" };
    }

    let syncedAccounts = 0;
    let syncedTabs = 0;
    let lastError = "";
    for (const target of candidateTabs) {
      try {
        const res = await syncTab(target.tabId, cookies, cfg);
        if (res?.skipped) continue;
        const results = Array.isArray(res?.results) ? res.results : [];
        const okResults = results.filter((r) => r.ok);
        if (okResults.length > 0) {
          syncedTabs += 1;
          syncedAccounts += okResults.reduce((acc, r) => acc + (r.accounts?.length ?? 0), 0);
        } else {
          const firstErr = results.find((r) => !r.ok)?.error;
          if (firstErr) lastError = firstErr;
        }
      } catch (err) {
        lastError = err instanceof Error ? err.message : String(err);
      }
    }

    if (syncedTabs > 0) {
      await saveConfig({
        lastCookieHash: cookieHash,
        lastSyncAt: Date.now(),
        lastSyncOk: true,
        lastSyncSummary: `${syncedAccounts} account${syncedAccounts === 1 ? "" : "s"}`,
        lastSyncError: "",
      });
      return { ok: true, syncedAccounts, syncedTabs };
    }

    if (lastError) {
      await saveConfig({
        lastSyncAt: Date.now(),
        lastSyncOk: false,
        lastSyncError: lastError,
      });
    }
    return { ok: false, error: lastError || "no_bridge" };
  } finally {
    syncInFlight = false;
  }
}

chrome.runtime.onInstalled.addListener(() => {
  void ensurePeriodicAlarm();
});

chrome.runtime.onStartup.addListener(() => {
  void ensurePeriodicAlarm();
  void runAutoSync({ force: false });
});

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === PERIODIC_ALARM || alarm.name === DEBOUNCE_ALARM) {
    void runAutoSync({ force: false });
  }
});

chrome.cookies.onChanged.addListener((changeInfo) => {
  if (changeInfo.removed) return;
  const c = changeInfo.cookie;
  if (!c || !AUTH_COOKIE_NAMES.has(c.name)) return;
  if (!c.domain.toLowerCase().endsWith("google.com")) return;
  void loadConfig().then((cfg) => {
    if (!cfg.autoSyncEnabled || !cfg.origins.length) return;
    return chrome.alarms.create(DEBOUNCE_ALARM, { delayInMinutes: 0.1 });
  });
});

chrome.tabs.onUpdated.addListener((_tabId, changeInfo, tab) => {
  if (changeInfo.status !== "complete" || !tab?.url) return;
  const origin = originFromUrl(tab.url);
  if (!origin) return;
  void loadConfig().then((cfg) => {
    if (!cfg.autoSyncEnabled || !cfg.origins.includes(origin)) return;
    return chrome.alarms.create(DEBOUNCE_ALARM, { delayInMinutes: 0.05 });
  });
});

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (!msg || typeof msg !== "object") return false;
  if (msg.type === "config-updated") {
    void ensurePeriodicAlarm().then(() => sendResponse({ ok: true }));
    return true;
  }
  if (msg.type === "sync-now") {
    void runAutoSync({ force: true }).then((res) => sendResponse(res));
    return true;
  }
  return false;
});
