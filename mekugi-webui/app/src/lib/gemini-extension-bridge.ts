import { acp, selectBestGeminiAccount, type AcpGeminiAccountInfo } from "./acp.svelte";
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

function summarizeAccounts(accounts: readonly AcpGeminiAccountInfo[]) {
  return accounts.map((acc) => ({
    id: acc.id,
    email: acc.email || acc.id,
    connected: acc.connected,
    ...(acc.usage?.fiveHour ? { fiveHourLeft: acc.usage.fiveHour.remainingPercent } : {}),
    ...(acc.usage?.weekly ? { weeklyLeft: acc.usage.weekly.remainingPercent } : {}),
  }));
}

function collectTargets(filter?: { machineId?: string; agentId?: string }) {
  const out: Array<{
    machineId: string;
    machineLabel: string;
    agentId: string;
    agentLabel: string;
    ready: boolean;
  }> = [];
  for (const machine of hub.machines) {
    if (filter?.machineId && machine.id !== filter.machineId) continue;
    const state = acp.forMachine(machine.id);
    if (!state || state.connection !== "open") continue;
    for (const agent of state.agents) {
      if (agent.kind !== "gemini") continue;
      if (filter?.agentId && agent.id !== filter.agentId) continue;
      out.push({
        machineId: machine.id,
        machineLabel: machine.label,
        agentId: agent.id,
        agentLabel: agent.label || "Gemini",
        ready: agent.ready,
      });
    }
  }
  return out;
}

export function installGeminiExtensionBridge(): void {
  if (typeof window === "undefined" || typeof document === "undefined") return;
  document.documentElement.dataset.mekugiWebui = "1";
  window.mekugiGeminiSync = {
    version: 1,
    status() {
      const targets: ExtensionGeminiTarget[] = collectTargets().map((t) => {
        const details = acp.forMachine(t.machineId)?.agentAuthDetails.get(t.agentId);
        const accounts = details?.accounts ?? [];
        const best = selectBestGeminiAccount(accounts);
        return {
          ...t,
          defaultAccountId: best?.id ?? details?.defaultAccountId,
          accounts: summarizeAccounts(accounts),
        };
      });
      return { targets };
    },
    async syncCookies(cookies, options = {}) {
      const serialized = typeof cookies === "string" ? cookies : JSON.stringify(cookies);
      const targets = collectTargets({
        machineId: options.machineId,
        agentId: options.agentId,
      });
      if (!targets.length) {
        return { results: [] };
      }
      const results: ExtensionSyncTargetResult[] = [];
      for (const target of targets) {
        const state = acp.forMachine(target.machineId);
        if (!state) continue;
        try {
          const res = await state.authenticateAgent(target.agentId, {
            methodId: "gemini-cookies",
            cookies: serialized,
            discoverAllAccounts: options.discoverAllAccounts ?? true,
            ...(Array.isArray(options.selectedAuthUsers)
              ? { selectedAuthUsers: options.selectedAuthUsers }
              : {}),
            ...(Array.isArray(options.selectedEmails)
              ? { selectedEmails: options.selectedEmails }
              : {}),
          });
          const details = state.agentAuthDetails.get(target.agentId);
          const accounts = details?.accounts ?? [];
          const best = selectBestGeminiAccount(accounts);
          const rawSkipped = Array.isArray(res.skippedAccounts) ? res.skippedAccounts : [];
          const skippedAccounts = rawSkipped
            .filter(
              (item): item is { email: string; reason: string } =>
                Boolean(item) &&
                typeof item === "object" &&
                typeof (item as { email?: unknown }).email === "string" &&
                typeof (item as { reason?: unknown }).reason === "string",
            )
            .map((item) => ({ email: item.email, reason: item.reason }));
          results.push({
            machineId: target.machineId,
            machineLabel: target.machineLabel,
            agentId: target.agentId,
            agentLabel: target.agentLabel,
            ok: true,
            defaultAccountId: best?.id ?? details?.defaultAccountId,
            accounts: summarizeAccounts(accounts),
            skippedAccounts,
          });
        } catch (err) {
          results.push({
            machineId: target.machineId,
            machineLabel: target.machineLabel,
            agentId: target.agentId,
            agentLabel: target.agentLabel,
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
