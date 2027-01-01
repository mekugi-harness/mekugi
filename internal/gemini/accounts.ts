import { homedir } from "node:os";
import { join } from "node:path";
import type { GeminiAccount } from "../../codex-rs/app-server-protocol/schema/typescript/v2/GeminiAccount";
import { resolveDevboxMcp } from "./devbox-mcp";
import { MultiAccountCookieStore, parseGoogleCookies, type StoredGeminiAccount } from "./gemini-cookies";
import { exhaustedUntil, GeminiWebClient, isFreeGeminiAccount, type GeminiEndpoints } from "./gemini-web";

export function cookieStore() {
  const base = process.env.XDG_STATE_HOME?.trim() || join(homedir(), ".local", "state");
  return new MultiAccountCookieStore(
    process.env.GEMINI_COOKIE_FILE?.trim() || join(base, "mekugi", "gemini", "cookies.json"),
  );
}

export type SyncOptions = {
  cookies?: string;
  discoverAllAccounts?: boolean;
  selectedAuthUsers?: number[];
  selectedEmails?: string[];
  authUser?: number;
  clear?: boolean;
  accountId?: string;
};

function devboxMatchOptions() {
  return {
    mcpId: process.env.GEMINI_DEVBOX_MCP_ID,
    mcpName: process.env.GEMINI_DEVBOX_MCP_NAME,
  };
}

export async function ensureDevboxPermissions(
  client: GeminiWebClient,
  signal?: AbortSignal,
): Promise<number> {
  const devbox = resolveDevboxMcp(await client.listMcpServers(signal), devboxMatchOptions());
  if (!devbox) return 0;
  return client.allowCustomMcpPermissions(devbox.id, signal).catch(() => 0);
}

async function requireDevbox(client: GeminiWebClient) {
  const devbox = resolveDevboxMcp(await client.listMcpServers(), devboxMatchOptions());
  if (!devbox) {
    throw new Error("Connect Mekugi Devbox in Gemini Web settings first.");
  }
  await client.allowCustomMcpPermissions(devbox.id).catch(() => 0);
}

// Only the connector writes the cookie file. A running turn or recording
// keeps its own jar and cannot undo a later sync or sign-out.
export async function syncAccounts(
  store: MultiAccountCookieStore,
  options: SyncOptions,
  endpoints?: Partial<GeminiEndpoints>,
) {
  const synced: StoredGeminiAccount[] = [];
  if (options.clear) {
    if (options.accountId) await store.removeAccount(options.accountId);
    else await store.clear();
  } else if (options.cookies) {
    const cookies = parseGoogleCookies(options.cookies);
    if (!cookies.length) throw new Error("No Google cookies found.");
    const allowed = options.selectedEmails?.map((email) => email.trim().toLowerCase());
    const seen = new Set<string>();
    let failure: unknown;
    const slots = options.discoverAllAccounts
      ? Array.from({ length: 10 }, (_, slot) => slot)
      : [options.authUser ?? 0];
    for (const authUser of slots) {
      if (options.selectedAuthUsers?.length && !options.selectedAuthUsers.includes(authUser)) continue;
      const client = new GeminiWebClient({ authUser, cookies }, { endpoints });
      try {
        const bootstrap = await client.init();
        const id = bootstrap.email.trim().toLowerCase();
        // Out-of-range authuser slots can wrap to the primary account.
        if (!id || seen.has(id)) break;
        seen.add(id);
        if (allowed?.length && !allowed.includes(id)) continue;
        if (isFreeGeminiAccount(bootstrap)) {
          throw new Error("A paid Gemini account is required.");
        }
        await requireDevbox(client);
        synced.push({
          id, email: bootstrap.email, state: client.cookieState(), updatedAt: Date.now(),
        });
      } catch (error) {
        failure ??= error;
        if (!client.info.connected && authUser > 0) break;
      }
    }
    // A previously saved account isn't proof of a successful refresh.
    // Verify the whole selection before atomically replacing its cookies.
    if (!synced.length || allowed?.some((id) => !synced.some((row) => row.id === id))
      || options.selectedAuthUsers?.some((slot) => !synced.some((row) => row.state.authUser === slot))) {
      throw failure ?? new Error("Could not sync every selected Gemini account.");
    }
    await store.upsertAccounts(...synced);
  }
  return {
    accounts: (await store.loadAll()).map(({ id, email }) => ({ id, email })),
    synced: synced.map(({ id }) => id),
  };
}

async function open(saved: StoredGeminiAccount, endpoints?: Partial<GeminiEndpoints>) {
  const client = new GeminiWebClient(saved.state, { endpoints });
  const bootstrap = await client.init();
  if (!bootstrap.email || (saved.email && bootstrap.email.toLowerCase() !== saved.email.toLowerCase())) {
    throw new Error("Gemini account changed. Sync Google cookies again.");
  }
  return { client, bootstrap };
}

export async function accountClient(
  store: MultiAccountCookieStore,
  id: string,
  endpoints?: Partial<GeminiEndpoints>,
) {
  const saved = (await store.loadAll()).find((account) => account.id === id);
  if (!saved) throw new Error("The selected Gemini account is not signed in.");
  return (await open(saved, endpoints)).client;
}

function rank(a: GeminiAccount, b: GeminiAccount) {
  const exhausted = (row: GeminiAccount) =>
    Number(row.fiveHourRemaining === 0 || row.weeklyRemaining === 0);
  return exhausted(a) - exhausted(b)
    || (b.fiveHourRemaining ?? -1) - (a.fiveHourRemaining ?? -1)
    || (b.weeklyRemaining ?? -1) - (a.weeklyRemaining ?? -1);
}

export async function catalog(
  store: MultiAccountCookieStore,
  id?: string | null,
  endpoints?: Partial<GeminiEndpoints>,
) {
  const saved = await store.loadAll();
  const results = await Promise.allSettled(saved.map(async (entry) => {
    const { client, bootstrap } = await open(entry, endpoints);
    const [, usage] = await Promise.all([
      requireDevbox(client), client.getUsageLimits().catch(() => null),
    ]);
    const reset = exhaustedUntil(usage);
    const account: GeminiAccount = {
      id: entry.id,
      email: bootstrap.email,
      fiveHourRemaining: usage?.fiveHour?.remainingPercent ?? null,
      weeklyRemaining: usage?.weekly?.remainingPercent ?? null,
      resetAt: reset ? new Date(reset).toISOString() : usage?.fiveHour?.resetsAt ?? null,
    };
    return { account, models: bootstrap.models };
  }));
  const available = results.flatMap((r) => r.status === "fulfilled" ? [r.value] : []);
  available.sort((a, b) => rank(a.account, b.account));
  const selected = id ? available.find((item) => item.account.id === id) : available[0];
  if (!selected && (id || saved.length)) {
    const failed = results[id ? saved.findIndex((row) => row.id === id) : 0];
    if (failed?.status === "rejected") throw failed.reason;
    throw new Error("The selected Gemini account is unavailable. Sync Google cookies again.");
  }
  return {
    gemini: {
      selectedId: selected?.account.id ?? null,
      accounts: available.map(({ account }) => account),
    },
    models: (selected?.models ?? []).map(({ mode, displayName, description, isDefault }) =>
      ({ mode, displayName, description, isDefault })),
  };
}
