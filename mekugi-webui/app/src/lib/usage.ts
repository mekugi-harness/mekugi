import type { AcpAgentQuotaSnapshot } from "./acp-transport";
import type {
  GeminiAccount,
  GetAccountRateLimitsResponse,
  RateLimitSnapshot,
  RateLimitWindow,
} from "./protocol";
export type UsageWindow = {
  label: string;
  usedPercent: number;
  resetsAt?: number | null;
};

export type UsageProviderCard = {
  id: string;
  label: string;
  kind: "codex" | "agy" | "gemini" | "acp";
  windows: UsageWindow[];
  loading?: boolean;
  stale?: boolean;
};

export type SidebarUsageState = {
  providers?: UsageProviderCard[];
  loading?: boolean;
};
import { TransportError, type Connection } from "./transport";

export const RATE_LIMIT_POLL_INTERVAL_MS = 120_000;

export interface MachineUsageSource {
  id: string;
  label: string;
  connection: Connection;
  rateLimits?: RateLimitSnapshot;
  rateLimitsLoading: boolean;
  rateLimitsUpdatedAt?: number;
  gemini?: { catalog?: import("./protocol").ModelListResponse };
}

export interface AcpMachineUsageSource {
  machineId: string;
  open: boolean;
  loading: boolean;
  agents: readonly AcpAgentQuotaSnapshot[];
}

function isCodexBucket(limitId: string | null | undefined): boolean {
  return limitId == null || limitId === "codex";
}

function hasAnyWindow(snapshot: RateLimitSnapshot | null | undefined): boolean {
  return Boolean(snapshot && (snapshot.primary != null || snapshot.secondary != null));
}

export function extractRateLimitSnapshot(
  response: GetAccountRateLimitsResponse | null | undefined,
): RateLimitSnapshot | undefined {
  if (!response) return undefined;
  const codexBucket = response.rateLimitsByLimitId?.codex;
  if (hasAnyWindow(codexBucket)) return codexBucket ?? undefined;
  if (isCodexBucket(response.rateLimits?.limitId) && hasAnyWindow(response.rateLimits)) {
    return response.rateLimits;
  }
  return undefined;
}

export function mergeRateLimitSnapshot(
  current: RateLimitSnapshot | undefined,
  incoming: RateLimitSnapshot | null | undefined,
): RateLimitSnapshot | undefined {
  if (!incoming || !isCodexBucket(incoming.limitId)) return current;
  const primary = incoming.primary ?? current?.primary ?? null;
  const secondary = incoming.secondary ?? current?.secondary ?? null;
  if (primary == null && secondary == null) return current;
  return {
    ...(current ?? incoming),
    ...incoming,
    limitId: incoming.limitId ?? current?.limitId ?? null,
    limitName: incoming.limitName ?? current?.limitName ?? null,
    normalModelSlug: incoming.normalModelSlug ?? current?.normalModelSlug ?? null,
    primary,
    secondary,
    credits: incoming.credits ?? current?.credits ?? null,
    individualLimit: incoming.individualLimit ?? current?.individualLimit ?? null,
    spendControlReached: incoming.spendControlReached ?? current?.spendControlReached ?? null,
    planType: incoming.planType ?? current?.planType ?? null,
    rateLimitReachedType: incoming.rateLimitReachedType ?? current?.rateLimitReachedType ?? null,
  };
}

export function formatRateLimitWindowLabel(window: RateLimitWindow, position: 0 | 1): string {
  const minutes = window.windowDurationMins;
  if (minutes == null || !Number.isFinite(minutes)) {
    return position === 0 ? "primary" : "secondary";
  }
  if (minutes === 10_080) return "weekly";
  if (minutes > 0 && minutes % 60 === 0) return `${minutes / 60}h`;
  return `${minutes}m`;
}

export function snapshotToUsageWindows(snapshot: RateLimitSnapshot | undefined): UsageWindow[] {
  if (!snapshot) return [];
  const windows: UsageWindow[] = [];
  if (snapshot.primary) {
    windows.push({
      label: formatRateLimitWindowLabel(snapshot.primary, 0),
      usedPercent: snapshot.primary.usedPercent,
      resetsAt: snapshot.primary.resetsAt,
    });
  }
  if (snapshot.secondary) {
    windows.push({
      label: formatRateLimitWindowLabel(snapshot.secondary, 1),
      usedPercent: snapshot.secondary.usedPercent,
      resetsAt: snapshot.secondary.resetsAt,
    });
  }
  return windows;
}

export function isRateLimitsUnsupportedError(error: unknown): boolean {
  if (!(error instanceof TransportError) || error.kind !== "refused") return false;
  const code = error.rpcError?.code;
  if (code === -32601 || code === -32600) return true;
  const message = (error.rpcError?.message ?? error.message).toLowerCase();
  return (
    message.includes("method not found") ||
    message.includes("not allowed") ||
    message.includes("authentication required")
  );
}

export function geminiQuota(account: GeminiAccount) {
  const parts: string[] = [];
  if (account.fiveHourRemaining != null) parts.push(`5h ${account.fiveHourRemaining}%`);
  if (account.weeklyRemaining != null) parts.push(`wk ${account.weeklyRemaining}%`);
  return parts.length ? parts.join(" · ") + " left" : undefined;
}

export function buildSidebarUsageState(
  machines: readonly MachineUsageSource[],
  allMachines: boolean,
  selected?: MachineUsageSource,
  acpSources: readonly AcpMachineUsageSource[] = [],
): SidebarUsageState | undefined {
  const scope = allMachines ? machines : selected ? [selected] : [];
  if (!scope.length) return undefined;
  const scopeIds = new Set(scope.map((m) => m.id));

  let bestCodex: MachineUsageSource | undefined;
  for (const machine of scope) {
    if (!hasAnyWindow(machine.rateLimits)) continue;
    if (!bestCodex) {
      bestCodex = machine;
      continue;
    }
    const machineOpen = machine.connection === "open";
    const bestOpen = bestCodex.connection === "open";
    if (machineOpen !== bestOpen) {
      if (machineOpen) bestCodex = machine;
      continue;
    }
    if ((machine.rateLimitsUpdatedAt ?? 0) > (bestCodex.rateLimitsUpdatedAt ?? 0)) {
      bestCodex = machine;
    }
  }

  const providers: UsageProviderCard[] = [];
  if (bestCodex) {
    const windows = snapshotToUsageWindows(bestCodex.rateLimits);
    if (windows.length) {
      providers.push({
        id: "codex",
        label: "Codex",
        kind: "codex",
        windows,
        stale: bestCodex.connection !== "open",
      });
    }
  }

  const gemini = new Map<string, UsageProviderCard>();
  for (const machine of scope) {
    const accounts = machine.gemini?.catalog?.gemini?.accounts ?? [];
    for (const account of accounts) {
      const windows: UsageWindow[] = [];
      if (account.fiveHourRemaining != null)
        windows.push({
          label: "5h",
          usedPercent: 100 - account.fiveHourRemaining,
          resetsAt: account.resetAt ? Date.parse(account.resetAt) / 1000 : undefined,
        });
      if (account.weeklyRemaining != null)
        windows.push({ label: "Weekly", usedPercent: 100 - account.weeklyRemaining });
      if (!windows.length || gemini.get(account.id)?.stale === false) continue;
      gemini.set(account.id, {
        id: "gemini:" + account.id,
        kind: "gemini",
        label: accounts.length > 1 ? account.email : "Gemini",
        windows,
        stale: machine.connection !== "open",
      });
    }
  }
  providers.push(...gemini.values());

  // Deduplicate ACP/AGY quota cards by (kind, group.id), preferring live open
  // connections and the most recently fetched snapshot.
  const acpCards = new Map<string, { card: UsageProviderCard; open: boolean; updatedAt: number }>();
  const acpOrder: string[] = [];
  let acpLoading = false;
  for (const source of acpSources) {
    if (!scopeIds.has(source.machineId)) continue;
    if (source.loading) acpLoading = true;
    for (const agent of source.agents) {
      const multiGroup = agent.groups.length > 1;
      for (const group of agent.groups) {
        if (!group.windows.length) continue;
        const cardId = `${agent.kind}:${group.id}`;
        const label = multiGroup ? group.name || agent.label : agent.label || group.name;
        const candidate = {
          card: {
            id: cardId,
            label,
            kind: agent.kind,
            windows: group.windows.map((w) => ({
              label: w.label,
              usedPercent: w.usedPercent,
              resetsAt: w.resetsAt ?? null,
            })),
            stale: !source.open,
          } satisfies UsageProviderCard,
          open: source.open,
          updatedAt: agent.updatedAt ?? 0,
        };
        const existing = acpCards.get(cardId);
        if (!existing) {
          acpCards.set(cardId, candidate);
          acpOrder.push(cardId);
        } else if (
          (candidate.open && !existing.open) ||
          (candidate.open === existing.open && candidate.updatedAt > existing.updatedAt)
        ) {
          acpCards.set(cardId, candidate);
        }
      }
    }
  }
  for (const cardId of acpOrder) {
    const entry = acpCards.get(cardId);
    if (entry) providers.push(entry.card);
  }

  const loading =
    !providers.length && (scope.some((machine) => machine.rateLimitsLoading) || acpLoading);
  if (!providers.length && !loading) return undefined;
  return { providers, loading };
}

const USAGE_CACHE_PREFIX = "mekugi.usage.v1.";

type CachedCodexUsage = {
  rateLimits: RateLimitSnapshot;
  updatedAt?: number;
};

function usageStorage(): Storage | undefined {
  if (typeof localStorage === "undefined") return undefined;
  return localStorage;
}

function codexCacheKey(machineId: string): string {
  return `${USAGE_CACHE_PREFIX}codex.${machineId}`;
}

function acpCacheKey(machineId: string): string {
  return `${USAGE_CACHE_PREFIX}acp.${machineId}`;
}

export function loadCachedCodexUsage(machineId: string): CachedCodexUsage | undefined {
  const storage = usageStorage();
  if (!storage || !machineId) return undefined;
  try {
    const raw = storage.getItem(codexCacheKey(machineId));
    if (!raw) return undefined;
    const parsed = JSON.parse(raw) as Partial<CachedCodexUsage> | null;
    if (!parsed || !hasAnyWindow(parsed.rateLimits)) return undefined;
    const updatedAt =
      typeof parsed.updatedAt === "number" && Number.isFinite(parsed.updatedAt)
        ? parsed.updatedAt
        : undefined;
    return { rateLimits: parsed.rateLimits as RateLimitSnapshot, updatedAt };
  } catch {
    return undefined;
  }
}

export function saveCachedCodexUsage(
  machineId: string,
  rateLimits: RateLimitSnapshot,
  updatedAt?: number,
): void {
  const storage = usageStorage();
  if (!storage || !machineId || !hasAnyWindow(rateLimits)) return;
  try {
    const payload: CachedCodexUsage = { rateLimits, ...(updatedAt != null ? { updatedAt } : {}) };
    storage.setItem(codexCacheKey(machineId), JSON.stringify(payload));
  } catch {
    // Ignore browser storage quota or privacy-mode errors.
  }
}

export function clearCachedCodexUsage(machineId: string): void {
  const storage = usageStorage();
  if (!storage || !machineId) return;
  try {
    storage.removeItem(codexCacheKey(machineId));
  } catch {
    // Ignore browser storage errors.
  }
}

export function loadCachedAcpUsage(machineId: string): AcpAgentQuotaSnapshot[] {
  const storage = usageStorage();
  if (!storage || !machineId) return [];
  try {
    const raw = storage.getItem(acpCacheKey(machineId));
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (snap): snap is AcpAgentQuotaSnapshot =>
        Boolean(snap) &&
        typeof snap === "object" &&
        (snap.kind === "agy" || snap.kind === "acp") &&
        typeof snap.agentId === "string" &&
        snap.agentId.length > 0 &&
        Array.isArray(snap.groups) &&
        snap.groups.length > 0,
    );
  } catch {
    return [];
  }
}

export function saveCachedAcpUsage(
  machineId: string,
  agents: readonly AcpAgentQuotaSnapshot[],
): void {
  const storage = usageStorage();
  if (!storage || !machineId) return;
  try {
    const valid = agents.filter((snap) => snap?.agentId && snap.groups?.length);
    if (!valid.length) {
      storage.removeItem(acpCacheKey(machineId));
      return;
    }
    storage.setItem(acpCacheKey(machineId), JSON.stringify(valid));
  } catch {
    // Ignore browser storage quota or privacy-mode errors.
  }
}

export function clearCachedAcpUsage(machineId: string): void {
  const storage = usageStorage();
  if (!storage || !machineId) return;
  try {
    storage.removeItem(acpCacheKey(machineId));
  } catch {
    // Ignore browser storage errors.
  }
}

export function clearCachedMachineUsage(machineId: string): void {
  clearCachedCodexUsage(machineId);
  clearCachedAcpUsage(machineId);
}
