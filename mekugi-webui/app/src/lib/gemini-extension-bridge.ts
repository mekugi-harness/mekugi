import { GEMINI_WEB } from "./protocol";
import type { Machine } from "./hub.svelte";
import { hub } from "./hub.svelte";

export interface ExtensionGeminiTarget {
  machineId: string;
  machineLabel: string;
  agentId: string;
  agentLabel: string;
  ready: boolean;
  defaultAccountId?: string;
  accounts: Array<{
    id: string;
    email: string;
    connected: boolean;
    fiveHourLeft?: number;
    weeklyLeft?: number;
  }>;
}

export interface ExtensionSyncTargetResult {
  machineId: string;
  machineLabel: string;
  agentId: string;
  agentLabel: string;
  ok: boolean;
  error?: string;
  defaultAccountId?: string;
  accounts: Array<{
    id: string;
    email: string;
    connected: boolean;
    fiveHourLeft?: number;
    weeklyLeft?: number;
  }>;
  skippedAccounts: Array<{ email: string; reason: string }>;
}

export interface MekugiGeminiExtensionBridge {
  version: number;
  status(): { targets: ExtensionGeminiTarget[] };
  syncCookies(
    cookies: unknown,
    options?: {
      machineId?: string;
      agentId?: string;
      discoverAllAccounts?: boolean;
      selectedAuthUsers?: number[];
      selectedEmails?: string[];
    },
  ): Promise<{ results: ExtensionSyncTargetResult[] }>;
}

declare global {
  interface Window {
    mekugiGeminiSync?: MekugiGeminiExtensionBridge;
  }
}

function describe(machine: Machine): ExtensionGeminiTarget {
  const catalog = machine.gemini?.catalog?.gemini;
  return {
    machineId: machine.id,
    machineLabel: machine.label,
    agentId: GEMINI_WEB,
    agentLabel: "Gemini",
    ready: !!catalog?.selectedId,
    defaultAccountId: catalog?.selectedId ?? undefined,
    accounts: (machine.gemini?.saved ?? []).map(({ id, email }) => {
      const live = catalog?.accounts.find((a) => a.id === id);
      return {
        id,
        email,
        connected: !!live,
        fiveHourLeft: live?.fiveHourRemaining ?? undefined,
        weeklyLeft: live?.weeklyRemaining ?? undefined,
      };
    }),
  };
}

function machines() {
  return hub.machines.filter((m) => m.connection === "open" && m.gemini);
}

export function installGeminiExtensionBridge(): void {
  if (typeof window === "undefined" || typeof document === "undefined") return;
  document.documentElement.dataset.mekugiWebui = "1";
  window.mekugiGeminiSync = {
    version: 1,
    status() {
      return { targets: machines().map(describe) };
    },
    async syncCookies(cookies, options = {}) {
      const serialized = typeof cookies === "string" ? cookies : JSON.stringify(cookies);
      const results: ExtensionSyncTargetResult[] = [];
      for (const machine of machines()) {
        if (options.machineId && options.machineId !== machine.id) continue;
        if (options.agentId && options.agentId !== GEMINI_WEB) continue;
        try {
          const synced = await machine.syncGemini({
            cookies: serialized,
            discoverAllAccounts: options.discoverAllAccounts ?? true,
            ...(Array.isArray(options.selectedAuthUsers)
              ? { selectedAuthUsers: options.selectedAuthUsers }
              : {}),
            ...(Array.isArray(options.selectedEmails)
              ? { selectedEmails: options.selectedEmails }
              : {}),
          });
          if (!synced.length) throw new Error("No Gemini accounts were synced.");
          const target = describe(machine);
          results.push({
            ...target,
            ok: true,
            accounts: target.accounts.filter(({ id }) => synced.includes(id)),
            skippedAccounts: [],
          });
        } catch (err) {
          results.push({
            ...describe(machine),
            ok: false,
            error: err instanceof Error ? err.message : "Could not sync Google accounts.",
            accounts: [],
            skippedAccounts: [],
          });
        }
      }
      return { results };
    },
  };
}
