export const STORAGE_KEY = "mekugiGeminiSyncConfig";

export const DEFAULT_CONFIG = {
  autoSyncEnabled: true,
  intervalMinutes: 15,
  origins: [],
  selectedAuthUsers: [],
  selectedEmails: [],
  lastCookieHash: "",
  lastSyncAt: 0,
  lastSyncOk: null,
  lastSyncSummary: "",
  lastSyncError: "",
};

export const AUTH_COOKIE_NAMES = new Set([
  "__Secure-1PSID",
  "__Secure-1PSIDTS",
  "__Secure-1PSIDCC",
  "__Secure-3PSID",
  "__Secure-3PSIDTS",
  "__Secure-3PSIDCC",
  "SAPISID",
  "__Secure-1PAPISID",
  "__Secure-3PAPISID",
  "SID",
  "SIDCC",
]);

export function originFromUrl(url) {
  try {
    const u = new URL(url);
    if (u.protocol !== "http:" && u.protocol !== "https:") return "";
    return u.origin;
  } catch {
    return "";
  }
}

export async function loadConfig() {
  try {
    const raw = await chrome.storage.local.get(STORAGE_KEY);
    const saved = raw?.[STORAGE_KEY];
    if (!saved || typeof saved !== "object") return { ...DEFAULT_CONFIG };
    return {
      ...DEFAULT_CONFIG,
      ...saved,
      origins: Array.isArray(saved.origins) ? saved.origins.filter((x) => typeof x === "string") : [],
      selectedAuthUsers: Array.isArray(saved.selectedAuthUsers)
        ? saved.selectedAuthUsers.filter((x) => typeof x === "number")
        : [],
      selectedEmails: Array.isArray(saved.selectedEmails)
        ? saved.selectedEmails.filter((x) => typeof x === "string")
        : [],
    };
  } catch {
    return { ...DEFAULT_CONFIG };
  }
}

export async function saveConfig(patch) {
  const current = await loadConfig();
  const next = { ...current, ...patch };
  await chrome.storage.local.set({ [STORAGE_KEY]: next });
  return next;
}

export async function resolveStoreId(tabId) {
  if (typeof tabId !== "number") return undefined;
  try {
    const stores = await chrome.cookies.getAllCookieStores();
    const match = stores.find((s) => Array.isArray(s.tabIds) && s.tabIds.includes(tabId));
    return match?.id;
  } catch {
    return undefined;
  }
}

export async function readGoogleCookies(storeId) {
  const storeOpt = storeId ? { storeId } : {};
  const [geminiCookies, accountCookies] = await Promise.all([
    chrome.cookies.getAll({ url: "https://gemini.google.com/app", ...storeOpt }),
    chrome.cookies.getAll({ url: "https://accounts.google.com/", ...storeOpt }),
  ]);
  const dedup = new Map();
  for (const c of [...geminiCookies, ...accountCookies]) {
    if (!c.name || !c.value) continue;
    const key = `${c.domain.toLowerCase()}|:${c.path || "/"}|:${c.name}`;
    if (!dedup.has(key)) {
      dedup.set(key, {
        name: c.name,
        value: c.value,
        domain: c.domain,
        path: c.path || "/",
        ...(typeof c.expirationDate === "number" ? { expirationDate: c.expirationDate } : {}),
        hostOnly: Boolean(c.hostOnly),
        httpOnly: Boolean(c.httpOnly),
        secure: Boolean(c.secure),
        ...(c.sameSite ? { sameSite: c.sameSite } : {}),
      });
    }
  }
  return [...dedup.values()];
}

export function hasRequiredGoogleSession(cookies) {
  const names = new Set(cookies.map((c) => c.name));
  const hasPsid = names.has("__Secure-1PSID") || names.has("SID");
  const hasSapisid =
    names.has("SAPISID") || names.has("__Secure-1PAPISID") || names.has("__Secure-3PAPISID");
  return hasPsid && hasSapisid;
}

export async function hashAuthCookies(cookies) {
  const parts = cookies
    .filter((c) => AUTH_COOKIE_NAMES.has(c.name))
    .map((c) => `${c.domain.toLowerCase()}|${c.name}=${c.value}`)
    .sort();
  const data = new TextEncoder().encode(parts.join("\n"));
  const digest = await crypto.subtle.digest("SHA-256", data);
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
}
