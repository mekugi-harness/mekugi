import { untrack } from "svelte";
import { SvelteMap } from "svelte/reactivity";
import {
  AcpConnector,
  type AcpAgentCatalog,
  type AcpAgentInfo,
  type AcpAgentQuotaSnapshot,
  type AcpConfigOption,
  type AcpConnection,
  type AcpContentBlock,
  type AcpModeState,
  type AcpModelState,
  type AcpNotification,
  type AcpPromptResult,
  type AcpQueueAddResult,
  type AcpQueueSteerResult,
  type AcpQueueTakeResult,
  type AcpQueuedMessage,
  type AcpSessionCapabilities,
  type AcpSessionListResult,
  type AcpSessionNewResult,
  type AcpSessionProcess,
  type AcpSessionSnapshotResult,
  type AcpSessionSubagent,
  type AcpSessionSummary,
  type AcpTurnUsage,
} from "./acp-transport";
import { createAcpProjectionState } from "./acp-catalog";
import type { AcpProjectionState, AcpUserImage } from "./acp-projection";
import { hub, type Machine } from "./hub.svelte";
import { threadUndoKey, undo } from "./undo.svelte";
import type { DeliveryState, Listed } from "./protocol";
import { errorText, selectionHash, TransportError } from "./transport";
import {
  clearCachedAcpUsage,
  loadCachedAcpUsage,
  RATE_LIMIT_POLL_INTERVAL_MS,
  saveCachedAcpUsage,
  type AcpMachineUsageSource,
} from "./usage";
import { compose, selectAcp, view } from "./view.svelte";

type AcpProjectionModule = typeof import("./acp-projection");

let acpProjection: AcpProjectionModule | undefined;
let acpProjectionPromise: Promise<AcpProjectionModule> | undefined;

function loadAcpProjection(): Promise<AcpProjectionModule> {
  if (acpProjection) return Promise.resolve(acpProjection);
  acpProjectionPromise ??= import("./acp-projection").then((mod) => {
    acpProjection = mod;
    return mod;
  });
  return acpProjectionPromise;
}

export interface AcpDraftImage {
  id: string;
  name: string;
  mimeType: string;
  data: string;
  previewUrl: string;
}

export interface AcpDraftTextAttachment {
  name: string;
  text: string;
  source?: string;
}

export interface AcpUsageWindow {
  usedPercent: number;
  remainingPercent: number;
  resetsAt?: string;
}

export interface AcpGeminiUsageLimits {
  fiveHour?: AcpUsageWindow;
  weekly?: AcpUsageWindow;
  useOverageAiCredits?: boolean;
  fetchedAt?: number;
}

export interface AcpGeminiAccountInfo {
  id: string;
  email: string;
  connected: boolean;
  devboxMcp?: { id: string; name: string };
  usage?: AcpGeminiUsageLimits | null;
  error?: string;
}

export interface AcpAgentAuthDetails {
  email?: string;
  devboxMcp?: { id: string; name: string };
  defaultAccountId?: string;
  accounts?: AcpGeminiAccountInfo[];
}

export function selectBestGeminiAccount(
  accounts: readonly AcpGeminiAccountInfo[] | undefined,
): AcpGeminiAccountInfo | undefined {
  if (!accounts?.length) return undefined;
  let best: AcpGeminiAccountInfo | undefined;
  let bestCombined = -1;
  let bestFive = -1;
  let bestWeekly = -1;
  for (const acc of accounts) {
    if (!acc.connected) continue;
    const five = acc.usage?.fiveHour?.remainingPercent ?? 100;
    const weekly = acc.usage?.weekly?.remainingPercent ?? 100;
    const combined = five + weekly;
    if (
      !best ||
      combined > bestCombined ||
      (combined === bestCombined && five > bestFive) ||
      (combined === bestCombined && five === bestFive && weekly > bestWeekly)
    ) {
      best = acc;
      bestCombined = combined;
      bestFive = five;
      bestWeekly = weekly;
    }
  }
  return best;
}

export interface AcpListedRow {
  key: string;
  stateId: string;
  owner: Machine;
  agentId: string;
  agentLabel: string;
  agentKind: "agy" | "gemini" | "acp";
  sessionId: string;
  thread: Listed;
  pinned?: boolean;
  wakeAt?: number;
  listedRunning?: boolean;
}

export class AcpThreadActions {
  constructor(
    readonly machine: Machine,
    readonly agentId: string,
    readonly threadId: string,
    private readonly cwd?: string,
    private readonly fixture?: {
      sessionCapabilities?: AcpSessionCapabilities;
      agentLabel?: string;
      agentKind?: AcpListedRow["agentKind"];
    },
  ) {}

  get workspace() {
    return this.cwd ?? this.agentInfo?.defaultCwd;
  }

  get stateId() {
    return acpThreadStateId(this.agentId, this.threadId);
  }

  get machineState(): AcpMachineState | undefined {
    if (this.fixture) return undefined;
    return acp.machines.get(this.machine.id);
  }

  get agentInfo() {
    return this.machineState?.agents.find((a) => a.id === this.agentId);
  }

  get sessionCapabilities() {
    return (
      this.fixture?.sessionCapabilities ?? this.agentInfo?.agentCapabilities?.sessionCapabilities
    );
  }

  get localRename() {
    return this.agentKind !== "gemini" && !this.sessionCapabilities?.setTitle;
  }

  get canRename() {
    return this.localRename || !!this.sessionCapabilities?.setTitle;
  }

  async rename(title: string) {
    const state = this.machineState;
    if (!state) return "Machine disconnected.";
    if (this.localRename) return hub.renameAcpThread(this.machine.id, this.stateId, title);
    return state.renameSession(this.agentId, this.threadId, title);
  }

  get canFork() {
    return this.agentKind !== "gemini" && !!this.sessionCapabilities?.fork;
  }

  async fork() {
    if (!this.canFork) return { error: "This agent does not support forking." };
    const state = this.machineState;
    if (!state) return { error: "Machine disconnected." };
    return state.forkSession(this.agentId, this.threadId, this.workspace);
  }

  get canClose() {
    return !!this.sessionCapabilities?.close;
  }

  get agentLabel(): string {
    return this.fixture?.agentLabel ?? this.agentInfo?.label ?? "Antigravity";
  }

  get agentKind(): "agy" | "gemini" | "acp" {
    return this.fixture?.agentKind ?? this.agentInfo?.kind ?? "agy";
  }
}

export function listedActions(row: AcpListedRow) {
  return new AcpThreadActions(row.owner, row.agentId, row.sessionId, row.thread.workspace);
}

export interface AcpFigureState {
  status: "loading" | "ready" | "error";
  raw?: string;
  error?: string;
}

export function acpThreadStateId(agentId: string, sessionId: string): string {
  return `acp:${agentId}:${sessionId}`;
}

export function acpSessionKey(agentId: string, sessionId: string): string {
  return `${agentId}\0${sessionId}`;
}

export function parseAcpTimestamp(value: string | number | undefined): number | undefined {
  if (typeof value === "number" && Number.isFinite(value) && value > 0) {
    return value < 1e12 ? value * 1000 : value;
  }
  if (typeof value === "string" && value.trim()) {
    const parsed = Date.parse(value);
    if (Number.isFinite(parsed) && parsed > 0) return parsed;
  }
  return undefined;
}

function isAcpSessionFocused(machineId: string, agentId: string, sessionId: string): boolean {
  return hub.isActivelyFocused(machineId, acpThreadStateId(agentId, sessionId));
}

function hasAsyncUserMessage(item: AcpProjectionState["items"][number] | undefined): boolean {
  return !!item && item.kind === "tool_call" && !!acpProjection?.asyncMessages(item).length;
}

function hasQuestionTool(item: AcpProjectionState["items"][number] | undefined): boolean {
  return (
    item?.kind === "tool_call" &&
    (item.mcp?.tool === "request_user_input_async" ||
      !!item.mekugiItems?.some(
        (ti) => ti.type === "agentMessage" && ti.delivery === "async" && ti.questions?.length,
      ))
  );
}

function listingChanges(
  update: Record<string, unknown>,
  prevProjection: AcpProjectionState,
  nextProjection: AcpProjectionState,
) {
  if (update.sessionUpdate === "agent_message_chunk") {
    const content = update.content as { type?: string; text?: string } | undefined;
    return {
      isMessage:
        content?.type === "text" && typeof content.text === "string" && content.text.length > 0,
      questionsChanged: false,
    };
  }
  if (update.sessionUpdate === "tool_call" || update.sessionUpdate === "tool_call_update") {
    const toolCallId = typeof update.toolCallId === "string" ? update.toolCallId : undefined;
    const prevItem = toolCallId
      ? prevProjection.items.find((it) => it.kind === "tool_call" && it.toolCallId === toolCallId)
      : undefined;
    const nextItem = toolCallId
      ? nextProjection.items.find((it) => it.kind === "tool_call" && it.toolCallId === toolCallId)
      : nextProjection.items.at(-1);
    return {
      isMessage: !hasAsyncUserMessage(prevItem) && hasAsyncUserMessage(nextItem),
      questionsChanged: hasQuestionTool(prevItem) || hasQuestionTool(nextItem),
    };
  }
  return { isMessage: false, questionsChanged: update.sessionUpdate === "user_message_chunk" };
}

function provisionalAcpTitle(text: string): string | undefined {
  const clean = text.trim().replace(/\s+/g, " ");
  if (!clean) return undefined;
  return Array.from(clean).slice(0, 60).join("").trim() || undefined;
}

export class AcpSessionState {
  readonly machineId: string;
  readonly agentId: string;
  readonly sessionId: string;
  title = $state<string | undefined>();
  cwd = $state<string | undefined>();
  updatedAt = $state<number | undefined>();
  projection = $state.raw<AcpProjectionState>(createAcpProjectionState());
  // Only loaded ACP sessions expose async questions. Reuse transcript
  // settlement without projecting unrelated tools or assistant messages.
  hasQuestion = $state(false);

  refreshQuestions(projection: AcpProjectionModule) {
    const { items } = this.projection;
    const first = items.findIndex(hasQuestionTool);
    if (first < 0) {
      this.hasQuestion = false;
      return;
    }
    const relevant = items.filter(
      (item, index) => index >= first && (item.kind === "user" || hasQuestionTool(item)),
    );
    this.hasQuestion =
      projection.projectAcpTranscript({ ...this.projection, items: relevant }, {}).questions
        .length > 0;
  }

  activeTurn = $state(false);
  activeTurnId = $state<string | undefined>();
  followUpSource = $state<string | undefined>();
  turnStartedAt = $state<number | undefined>();
  lastActivityAt = $state<number | undefined>();
  latestDelivery = $state.raw<
    | {
        itemId: string;
        clientId?: string;
        state: DeliveryState;
        error?: string;
      }
    | undefined
  >();
  attached = $state(false);
  loaded = $state(false);
  loading = $state(false);
  error = $state<string | undefined>();
  stopReason = $state<string | undefined>();
  turnUsage = $state.raw<AcpTurnUsage | undefined>();
  totalItems = $state(0);
  startIndex = $state(0);
  hasEarlier = $state(false);
  loadingEarlier = $state(false);
  runtimeActivity = $state<string | undefined>();
  runtimeWorking = $state(false);
  listedRunning = $state(false);

  get working(): boolean {
    return (
      this.activeTurn ||
      this.listedRunning ||
      this.runtimeWorking ||
      this.subagents.some((s) => s.state === "working")
    );
  }
  subagents = $state.raw<AcpSessionSubagent[]>([]);
  processes = $state.raw<AcpSessionProcess[]>([]);
  queued = $state.raw<AcpQueuedMessage[]>([]);
  draftText = $state("");
  draftImages = $state.raw<AcpDraftImage[]>([]);

  constructor(
    machineId: string,
    agentId: string,
    sessionId: string,
    initial?: { title?: string; cwd?: string; updatedAt?: number },
  ) {
    this.machineId = machineId;
    this.agentId = agentId;
    this.sessionId = sessionId;
    this.title = initial?.title;
    this.cwd = initial?.cwd;
    this.updatedAt = initial?.updatedAt;
  }
}

export class AcpMachineState {
  readonly machine: Machine;
  connection = $state<AcpConnection>("idle");
  agents = $state.raw<AcpAgentInfo[]>([]);
  rows = $state.raw<AcpListedRow[]>([]);
  wakeups = $state.raw<Record<string, number>>({});
  sessions = new SvelteMap<string, AcpSessionState>();
  figures = new SvelteMap<string, AcpFigureState>();
  agentUsage = new SvelteMap<string, AcpAgentQuotaSnapshot>();
  agentUsageLoading = $state(false);
  agentAuthDetails = new SvelteMap<string, AcpAgentAuthDetails>();
  // Remember latest advertised configOptions/models/modes per agent for NewThread pickers.
  agentConfigHints = new SvelteMap<
    string,
    {
      configOptions?: AcpConfigOption[];
      modes?: AcpModeState;
      models?: AcpModelState;
    }
  >();
  agentCatalogErrors = new SvelteMap<string, string>();
  #connector: AcpConnector;
  #stopConnect?: () => void;
  #stopNotifications?: () => void;
  #figureInFlight = new Map<string, Promise<void>>();
  #catalogInFlight = new Map<string, Promise<void>>();
  #attachInFlight = new Map<string, Promise<AcpSessionState>>();
  #attachRefs = new Map<string, number>();
  #pendingDetach = new Map<string, ReturnType<typeof setTimeout>>();
  #pendingNotifications: AcpNotification[] = [];
  #lastListSync = 0;
  #listRevision = 0;
  #appliedLists = new Map<string, number>();
  #connectionRevision = 0;
  #usageController?: AbortController;
  #usagePollTimer?: ReturnType<typeof setInterval>;
  #usageUnsupported = false;

  constructor(machine: Machine) {
    this.machine = machine;
    this.#connector = new AcpConnector(machine.endpoint, machine.saved().token);
    for (const snap of loadCachedAcpUsage(machine.id)) {
      this.agentUsage.set(snap.agentId, snap);
    }
  }

  get token(): string {
    return this.#connector.token;
  }

  get readyAgents(): AcpAgentInfo[] {
    if (this.connection !== "open") return [];
    return this.agents.filter((agent) => agent.ready);
  }

  get selectableAgents(): AcpAgentInfo[] {
    if (this.connection !== "open") return [];
    return this.agents.filter((agent) => agent.ready || agent.kind === "gemini");
  }

  #storeAuthDetails(agentId: string, result: Record<string, unknown> | undefined): void {
    if (!result) return;
    if (result.authenticated === false) {
      this.agentAuthDetails.delete(agentId);
      return;
    }
    const email = typeof result.email === "string" && result.email ? result.email : undefined;
    const rawMcp =
      result.devboxMcp && typeof result.devboxMcp === "object"
        ? (result.devboxMcp as { id?: unknown; name?: unknown })
        : undefined;
    const devboxMcp =
      rawMcp && typeof rawMcp.id === "string" && typeof rawMcp.name === "string"
        ? { id: rawMcp.id, name: rawMcp.name }
        : undefined;
    const defaultAccountId =
      typeof result.defaultAccountId === "string" && result.defaultAccountId
        ? result.defaultAccountId
        : undefined;
    const rawAccounts = Array.isArray(result.accounts) ? result.accounts : undefined;
    const accounts: AcpGeminiAccountInfo[] | undefined = rawAccounts
      ?.filter((a): a is Record<string, unknown> => Boolean(a) && typeof a === "object")
      .map((a) => {
        const mcp =
          a.devboxMcp && typeof a.devboxMcp === "object"
            ? (a.devboxMcp as { id?: unknown; name?: unknown })
            : undefined;
        return {
          id: typeof a.id === "string" ? a.id : "",
          email: typeof a.email === "string" ? a.email : "",
          connected: a.connected === true,
          ...(mcp && typeof mcp.id === "string" && typeof mcp.name === "string"
            ? { devboxMcp: { id: mcp.id, name: mcp.name } }
            : {}),
          usage: (a.usage as AcpGeminiUsageLimits | null | undefined) ?? null,
          ...(typeof a.error === "string" && a.error ? { error: a.error } : {}),
        };
      })
      .filter((a) => Boolean(a.id));
    if (email || devboxMcp || accounts?.length) {
      this.agentAuthDetails.set(agentId, { email, devboxMcp, defaultAccountId, accounts });
    }
  }

  async authenticateAgent(
    agentId: string,
    params: Record<string, unknown>,
  ): Promise<Record<string, unknown>> {
    const result = await this.#connector.request<Record<string, unknown>>("authenticate", {
      agentId,
      ...params,
    });
    this.#storeAuthDetails(agentId, result);
    const list = await this.#connector.request<{ agents?: AcpAgentInfo[] }>("bridge/agents/list");
    if (Array.isArray(list.agents)) {
      this.agents = list.agents;
    }
    void this.refreshSessions(true);
    void this.ensureCatalog(agentId);
    return result;
  }

  async refreshAgentAuthStatus(
    agentId: string,
    refreshUsage = false,
  ): Promise<AcpAgentAuthDetails | undefined> {
    try {
      const result = await this.#connector.request<Record<string, unknown>>("authenticate", {
        agentId,
        statusOnly: true,
        ...(refreshUsage ? { refreshUsage: true } : {}),
      });
      this.#storeAuthDetails(agentId, result);
      return this.agentAuthDetails.get(agentId);
    } catch {
      return this.agentAuthDetails.get(agentId);
    }
  }

  async clearAgentAuth(agentId: string, accountId?: string): Promise<void> {
    const result = await this.#connector.request<Record<string, unknown>>("authenticate", {
      agentId,
      clear: true,
      ...(accountId ? { accountId } : {}),
    });
    if (accountId && result?.authenticated === true) {
      this.#storeAuthDetails(agentId, result);
    } else {
      this.agentAuthDetails.delete(agentId);
    }
    const list = await this.#connector.request<{ agents?: AcpAgentInfo[] }>("bridge/agents/list");
    if (Array.isArray(list.agents)) {
      this.agents = list.agents;
    }
    void this.refreshSessions(true);
  }

  agent(agentId: string): AcpAgentInfo | undefined {
    return this.agents.find((agent) => agent.id === agentId);
  }

  start(): void {
    this.#stopConnect?.();
    this.#stopNotifications?.();
    this.#stopNotifications = this.#connector.onNotification((notification) => {
      this.#handleNotification(notification);
    });
    this.#stopConnect = this.#connector.connect(
      (state) => {
        this.connection = state;
        if (state !== "open") {
          this.#appliedLists.clear();
          this.#connectionRevision++;
          this.#attachInFlight.clear();
          this.wakeups = {};
          this.#stopUsagePolling();
        }
      },
      (info) => {
        this.agents = info.agents ?? [];
        if (info.wakeups) this.wakeups = info.wakeups;
        if (this.agents.length) void loadAcpProjection();
        for (const agent of this.agents) {
          if (agent.catalog) {
            this.#recordConfigHints(agent.id, agent.catalog);
          }
        }
        this.#usageUnsupported = false;
        // Restore subscriptions without adding another view reference.
        for (const [key, session] of this.sessions) {
          if ((this.#attachRefs.get(key) ?? 0) > 0 || session.activeTurn) {
            void this.#refreshSnapshot(session);
          }
        }
        void this.refreshSessions(true);
        if (this.#hasQuotaAgents()) {
          void this.refreshUsage(false);
          this.#startUsagePolling();
        }
      },
    );
  }

  async ensureCatalog(agentId: string, cwd?: string): Promise<AcpAgentCatalog | undefined> {
    const existing = untrack(() => this.agentConfigHints.get(agentId));
    if (existing?.configOptions?.length || existing?.models?.availableModels?.length) {
      return existing;
    }
    const inflight = this.#catalogInFlight.get(agentId);
    if (inflight) {
      await inflight;
      return untrack(() => this.agentConfigHints.get(agentId));
    }
    const req = this.#connector
      .fetchAgentCatalog(agentId, cwd)
      .then((catalog) => {
        this.agentCatalogErrors.delete(agentId);
        if (catalog) this.#recordConfigHints(agentId, catalog);
      })
      .catch((err) => {
        const message = err instanceof Error ? err.message : String(err || "");
        if (message) this.agentCatalogErrors.set(agentId, message);
      })
      .finally(() => {
        this.#catalogInFlight.delete(agentId);
      });
    this.#catalogInFlight.set(agentId, req);
    await req;
    return untrack(() => this.agentConfigHints.get(agentId));
  }

  #hasQuotaAgents(): boolean {
    return this.agents.some((agent) => agent.kind === "agy" || agent.kind === "gemini");
  }

  #clearUsagePollTimer(): void {
    if (this.#usagePollTimer !== undefined) {
      clearInterval(this.#usagePollTimer);
      this.#usagePollTimer = undefined;
    }
  }

  #startUsagePolling(): void {
    this.#clearUsagePollTimer();
    if (this.#usageUnsupported || !this.#hasQuotaAgents()) return;
    this.#usagePollTimer = setInterval(() => {
      if (this.connection !== "open" || this.#usageUnsupported || !this.#hasQuotaAgents()) {
        this.#stopUsagePolling();
        return;
      }
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      void this.refreshUsage(false);
    }, RATE_LIMIT_POLL_INTERVAL_MS);
  }

  #stopUsagePolling(): void {
    this.#clearUsagePollTimer();
    this.#usageController?.abort();
    this.#usageController = undefined;
    this.agentUsageLoading = false;
  }

  async refreshUsage(forceRefresh = false): Promise<void> {
    if (this.#usageUnsupported || this.connection !== "open" || !this.#hasQuotaAgents()) return;
    this.#usageController?.abort();
    const controller = new AbortController();
    this.#usageController = controller;
    if (!this.agentUsage.size) this.agentUsageLoading = true;
    try {
      const result = await this.#connector.fetchAgentUsage(
        undefined,
        forceRefresh,
        controller.signal,
      );
      if (controller.signal.aborted) return;
      let updated = false;
      for (const snap of result?.agents ?? []) {
        if (snap?.agentId && snap.groups?.length) {
          const current = this.agentUsage.get(snap.agentId);
          if (current && current.updatedAt > snap.updatedAt) continue;
          this.agentUsage.set(snap.agentId, snap);
          updated = true;
        }
      }
      if (updated) {
        saveCachedAcpUsage(this.machine.id, [...this.agentUsage.values()]);
      }
    } catch (error) {
      if (controller.signal.aborted) return;
      if (
        error instanceof TransportError &&
        error.kind === "refused" &&
        error.rpcError?.code === -32601
      ) {
        this.#usageUnsupported = true;
        this.#stopUsagePolling();
      }
    } finally {
      if (this.#usageController === controller) {
        this.#usageController = undefined;
        this.agentUsageLoading = false;
      }
    }
  }

  authorize(token: string): void {
    this.#stopUsagePolling();
    this.agentUsage.clear();
    clearCachedAcpUsage(this.machine.id);
    this.#usageUnsupported = false;
    this.#connector.authorize(token);
  }

  close(): void {
    this.#stopUsagePolling();
    this.#stopConnect?.();
    this.#stopNotifications?.();
    this.#connector.close();
    this.connection = "idle";
  }

  request<T>(method: string, params?: unknown, signal?: AbortSignal): Promise<T> {
    return this.#connector.request<T>(method, params, { signal });
  }

  searchFiles(cwd: string, query: string, signal?: AbortSignal): Promise<string[]> {
    return this.#connector.searchFiles(cwd, query, signal);
  }

  getOrCreateSession(
    agentId: string,
    sessionId: string,
    initial?: { title?: string; cwd?: string; updatedAt?: number },
  ): AcpSessionState {
    const key = acpSessionKey(agentId, sessionId);
    let session = this.sessions.get(key);
    if (!session) {
      const existingRow = this.rows.find((r) => r.agentId === agentId && r.sessionId === sessionId);
      session = new AcpSessionState(this.machine.id, agentId, sessionId, {
        title: initial?.title ?? existingRow?.thread.title,
        cwd: initial?.cwd ?? existingRow?.thread.workspace,
        updatedAt: initial?.updatedAt ?? existingRow?.thread.updated,
      });
      session.listedRunning = !!existingRow?.listedRunning;
      this.sessions.set(key, session);
    } else {
      if (initial?.title && !session.title) session.title = initial.title;
      if (initial?.cwd && !session.cwd) session.cwd = initial.cwd;
      if (initial?.updatedAt && (!session.updatedAt || initial.updatedAt > session.updatedAt)) {
        session.updatedAt = initial.updatedAt;
      }
    }
    return session;
  }

  async refreshSessions(force = false): Promise<void> {
    if (this.connection !== "open") return;
    if (!force && Date.now() - this.#lastListSync < 10_000) return;
    this.#lastListSync = Date.now();
    const revision = ++this.#listRevision;
    const ready = this.agents.filter((agent) => agent.ready);
    if (!ready.length) {
      this.rows = [];
      return;
    }

    const connection = this.#connectionRevision;
    this.rows = this.rows.filter((row) => this.agent(row.agentId)?.ready);
    await Promise.all(
      ready.map(async (agent) => {
        const result = await this.#connector
          .request<AcpSessionListResult>("session/list", { agentId: agent.id })
          .catch(() => undefined);
        // Apply each agent independently. A slower poll may still be the
        // freshest result until a newer response actually arrives.
        if (
          !result ||
          connection !== this.#connectionRevision ||
          !this.agent(agent.id)?.ready ||
          revision <= (this.#appliedLists.get(agent.id) ?? 0)
        )
          return;
        this.#appliedLists.set(agent.id, revision);
        this.#applyListing(agent, result);
      }),
    );
  }

  #applyListing(agent: AcpAgentInfo, result: AcpSessionListResult): void {
    const prevByKey = new Map(
      this.rows.filter((row) => row.agentId === agent.id).map((row) => [row.key, row]),
    );
    const nextRows = this.rows.filter((row) => row.agentId !== agent.id);
    const seen = new Set<string>();
    for (const summary of result.sessions ?? []) {
      const alias = summary["_meta"]?.remoteCid;
      if (agent.kind === "gemini" && alias) {
        this.#redirectAlias(agent.id, alias, summary.sessionId);
      }
      const row = this.#summaryToRow(agent, summary, prevByKey);
      if (!seen.has(row.key)) {
        seen.add(row.key);
        nextRows.push(row);
      }
    }

    // Retain any locally-created active sessions not yet returned by session/list.
    for (const session of this.sessions.values()) {
      if (session.agentId !== agent.id) continue;
      const rowKey = this.#rowKey(agent.id, session.sessionId);
      if (seen.has(rowKey)) continue;
      seen.add(rowKey);
      nextRows.push(
        this.#buildRow(agent, {
          sessionId: session.sessionId,
          cwd: session.cwd,
          title: session.title,
          updatedAt: session.updatedAt,
          pinned: prevByKey.get(rowKey)?.pinned,
        }),
      );
    }

    this.rows = nextRows;
  }

  #redirectAlias(agentId: string, cid: string, draft: string): void {
    if (!cid.startsWith("c_") || !draft.startsWith("gemini-draft:")) return;
    const key = acpSessionKey(agentId, cid);
    const alias = this.sessions.get(key);
    if (alias) {
      const target = this.getOrCreateSession(agentId, draft);
      if (!target.draftText) target.draftText = alias.draftText;
      if (!target.draftImages.length) target.draftImages = alias.draftImages;
      this.sessions.delete(key);
      this.#attachRefs.delete(key);
      this.rows = this.rows.filter((row) => row.key !== this.#rowKey(agentId, cid));
    }
    if (view.machine === this.machine.id && view.acpAgent === agentId && view.acpSession === cid) {
      selectAcp(this.machine.id, agentId, draft, true);
    }
  }

  #rowKey(agentId: string, sessionId: string): string {
    return `acp:${this.machine.id.length}:${this.machine.id}:${agentId}:${sessionId}`;
  }

  #summaryToRow(
    agent: AcpAgentInfo,
    summary: AcpSessionSummary,
    prevByKey: Map<string, AcpListedRow>,
  ): AcpListedRow {
    const key = this.#rowKey(agent.id, summary.sessionId);
    const prev = prevByKey.get(key);
    const active = this.sessions.get(acpSessionKey(agent.id, summary.sessionId));
    // Gemini publishes generated titles through session/list, not session/update.
    const title = summary.title?.trim() || active?.title || prev?.thread.title;
    if (agent.kind === "gemini" && active && title) active.title = title;
    const parsedUpdated = parseAcpTimestamp(summary.updatedAt);
    const updated = Math.max(parsedUpdated ?? 0, prev?.thread.updated ?? 0, active?.updatedAt ?? 0);
    const meta = summary["_meta"];
    const listedRunning = agent.kind === "gemini" && meta?.running === true;
    if (active) {
      const wasRunning = active.listedRunning;
      active.listedRunning = listedRunning;
      // A remote provider turn has no local turn/ended notification.
      if (wasRunning && !active.working && active.attached) void this.#refreshSnapshot(active);
    }
    return this.#buildRow(agent, {
      sessionId: summary.sessionId,
      cwd: summary.cwd || active?.cwd || prev?.thread.workspace,
      title,
      updatedAt: updated || undefined,
      running: meta?.running,
      listedRunning,
      pinned: meta?.pinned === true ? true : undefined,
    });
  }

  #buildRow(
    agent: AcpAgentInfo,
    summary: {
      sessionId: string;
      cwd?: string;
      title?: string;
      updatedAt?: number;
      running?: boolean;
      listedRunning?: boolean;
      waiting?: number;
      pinned?: boolean;
    },
  ): AcpListedRow {
    const active = this.sessions.get(acpSessionKey(agent.id, summary.sessionId));
    const waiting =
      summary.waiting !== undefined
        ? summary.waiting || undefined
        : active?.projection.pendingPermissions.length || undefined;
    const listedRunning = summary.listedRunning ?? active?.listedRunning;
    const running = !!(summary.running || listedRunning || active?.working);
    const stateId = acpThreadStateId(agent.id, summary.sessionId);
    return {
      key: this.#rowKey(agent.id, summary.sessionId),
      stateId,
      owner: this.machine,
      agentId: agent.id,
      agentLabel: agent.label,
      agentKind: agent.kind,
      sessionId: summary.sessionId,
      pinned: summary.pinned || undefined,
      listedRunning,
      thread: {
        id: stateId,
        title: summary.title || undefined,
        workspace: summary.cwd || undefined,
        updated: summary.updatedAt,
        status: {
          running,
          text: waiting ? "Waiting for approval" : running ? "Working" : "Idle",
        },
        waiting,
      },
    };
  }

  upsertListing(
    agentId: string,
    sessionId: string,
    patch?: {
      title?: string;
      cwd?: string;
      updatedAt?: number;
      running?: boolean;
      waiting?: number;
    },
  ): AcpListedRow | undefined {
    const agent = this.agent(agentId);
    if (!agent) return undefined;
    const key = this.#rowKey(agentId, sessionId);
    const index = this.rows.findIndex((row) => row.key === key);
    const existing = index >= 0 ? this.rows[index] : undefined;
    const active = this.sessions.get(acpSessionKey(agentId, sessionId));
    const updated = Math.max(
      patch?.updatedAt ?? 0,
      existing?.thread.updated ?? 0,
      active?.updatedAt ?? 0,
    );
    const nextRow = this.#buildRow(agent, {
      sessionId,
      title: patch?.title ?? active?.title ?? existing?.thread.title,
      cwd: patch?.cwd ?? active?.cwd ?? existing?.thread.workspace,
      updatedAt: updated || undefined,
      running: patch?.running ?? active?.working ?? existing?.thread.status.running,
      listedRunning: active?.listedRunning ?? existing?.listedRunning,
      waiting: patch?.waiting,
      pinned: existing?.pinned,
    });
    const next = this.rows.slice();
    if (index >= 0) next[index] = nextRow;
    else next.unshift(nextRow);
    this.rows = next;
    return nextRow;
  }

  #syncReadState(agentId: string, sessionId: string, row?: AcpListedRow): void {
    if (!row) return;
    if (isAcpSessionFocused(this.machine.id, agentId, sessionId)) {
      void hub.markRead(this.machine.id, row.stateId, row.thread, true);
    } else {
      void hub.markUnread(this.machine.id, row.stateId);
    }
  }

  #recordConfigHints(
    agentId: string,
    result: {
      configOptions?: AcpConfigOption[];
      modes?: AcpModeState;
      models?: AcpModelState;
    },
  ): void {
    const prev = this.agentConfigHints.get(agentId);
    const next = {
      configOptions: result.configOptions ?? prev?.configOptions,
      modes: result.modes ?? prev?.modes,
      models: result.models ?? prev?.models,
    };
    if (next.configOptions || next.modes || next.models) {
      this.agentConfigHints.set(agentId, next);
    }
  }

  #handleNotification(notification: AcpNotification): void {
    const needsProjection =
      notification.method === "session/update" ||
      notification.method === "bridge/permission/request" ||
      notification.method === "bridge/permission/resolved" ||
      notification.method === "bridge/session/prompt/started" ||
      notification.method === "bridge/session/turn/ended";
    if (needsProjection && (!acpProjection || this.#pendingNotifications.length)) {
      this.#pendingNotifications.push(notification);
      if (this.#pendingNotifications.length === 1) {
        void loadAcpProjection().then((mod) => {
          const queued = this.#pendingNotifications.splice(0);
          for (const item of queued) this.#applyNotification(item, mod);
        });
      }
      return;
    }
    this.#applyNotification(notification, acpProjection);
  }

  #applyNotification(notification: AcpNotification, projection?: AcpProjectionModule): void {
    switch (notification.method) {
      case "bridge/agent/status": {
        const incoming = notification.params?.agent;
        if (!incoming) return;
        const index = this.agents.findIndex((a) => a.id === incoming.id);
        const next = this.agents.slice();
        if (index >= 0) next[index] = incoming;
        else next.push(incoming);
        this.agents = next;
        void loadAcpProjection();
        if (incoming.ready) {
          this.agentCatalogErrors.delete(incoming.id);
          void this.ensureCatalog(incoming.id);
          void this.refreshSessions(true);
          if (incoming.kind === "agy" || incoming.kind === "gemini") {
            void this.refreshUsage(false);
            this.#startUsagePolling();
          }
        } else {
          this.agentConfigHints.delete(incoming.id);
        }
        break;
      }

      case "bridge/agent/usage": {
        const snap = notification.params;
        if (snap?.agentId) {
          if (snap.groups?.length) {
            this.agentUsage.set(snap.agentId, snap);
          } else {
            this.agentUsage.delete(snap.agentId);
          }
          this.agentUsageLoading = false;
          saveCachedAcpUsage(this.machine.id, [...this.agentUsage.values()]);
        }
        break;
      }

      case "session/update": {
        const { agentId, sessionId, update } = notification.params ?? {};
        if (!agentId || !sessionId || !update || !projection) return;
        const session = this.getOrCreateSession(agentId, sessionId);
        const prevProjection = session.projection;
        const nextProjection = projection.applyAcpSessionUpdate(prevProjection, update, () => {
          if (!session.loading && this.connection === "open") {
            void this.#refreshSnapshot(session);
          }
        });
        session.projection = nextProjection;
        if (update.sessionUpdate === "session_info_update" && update.title?.trim()) {
          session.title = nextProjection.title;
        }
        if (nextProjection.configOptions.length || nextProjection.modes) {
          this.#recordConfigHints(agentId, {
            configOptions: nextProjection.configOptions.length
              ? nextProjection.configOptions
              : undefined,
            modes: nextProjection.modes,
          });
        }
        const now = Date.now();
        const { isMessage, questionsChanged } = listingChanges(
          update,
          prevProjection,
          nextProjection,
        );
        if (questionsChanged) session.refreshQuestions(projection);
        if (isMessage) session.updatedAt = now;
        session.lastActivityAt = now;
        if (session.latestDelivery && session.latestDelivery.state !== "read") {
          session.latestDelivery = { ...session.latestDelivery, state: "read" };
        }
        const hasLiveItem = nextProjection.items.some(
          (it) =>
            (it.kind === "tool_call" && (it.status === "in_progress" || it.status === "pending")) ||
            ((it.kind === "thought" || it.kind === "assistant") && it.streaming),
        );
        const row = this.upsertListing(agentId, sessionId, {
          title: session.title,
          ...(isMessage ? { updatedAt: now } : {}),
          running: hasLiveItem || session.working,
        });
        if (isMessage) this.#syncReadState(agentId, sessionId, row);
        break;
      }

      case "bridge/permission/request": {
        const { agentId, sessionId, requestId, params } = notification.params ?? {};
        if (!agentId || !sessionId || !requestId || !params || !projection) return;
        const session = this.getOrCreateSession(agentId, sessionId);
        session.projection = projection.applyAcpPermissionRequest(session.projection, {
          requestId,
          agentId,
          sessionId,
          params,
        });
        this.upsertListing(agentId, sessionId, {
          waiting: session.projection.pendingPermissions.length,
        });
        break;
      }

      case "bridge/permission/resolved": {
        const { agentId, sessionId, requestId } = notification.params ?? {};
        if (!agentId || !sessionId || !requestId || !projection) return;
        const session = this.sessions.get(acpSessionKey(agentId, sessionId));
        if (!session) return;
        session.projection = projection.applyAcpPermissionResolved(session.projection, requestId);
        this.upsertListing(agentId, sessionId, {
          waiting: session.projection.pendingPermissions.length,
        });
        break;
      }

      case "bridge/session/runtime": {
        const { agentId, sessionId, activity, working, subagents, processes } =
          notification.params ?? {};
        if (!agentId || !sessionId) return;
        const session = this.sessions.get(acpSessionKey(agentId, sessionId));
        if (!session) return;
        session.runtimeActivity = activity || undefined;
        session.runtimeWorking = !!working;
        session.subagents = subagents ?? [];
        session.processes = processes ?? [];
        if (session.working) {
          session.lastActivityAt = Date.now();
        }
        this.upsertListing(agentId, sessionId, {
          running: session.working,
          waiting: session.projection.pendingPermissions.length,
        });
        break;
      }

      case "bridge/wakeups/changed": {
        this.wakeups = notification.params?.nextAt ?? {};
        break;
      }

      case "bridge/session/title/changed": {
        const { agentId, sessionId, title } = notification.params;
        if (!agentId || !sessionId || !title) return;
        const session = this.sessions.get(acpSessionKey(agentId, sessionId));
        if (session) session.title = title;
        this.upsertListing(agentId, sessionId, { title });
        break;
      }

      case "bridge/session/cwd/changed": {
        const { agentId, sessionId, cwd } = notification.params;
        if (!agentId || !sessionId || !cwd) return;
        const session = this.sessions.get(acpSessionKey(agentId, sessionId));
        if (session) session.cwd = cwd;
        this.upsertListing(agentId, sessionId, { cwd });
        break;
      }

      case "bridge/session/queue/changed": {
        const params = notification.params;
        if (!params?.agentId || !params.sessionId) return;
        const session = this.getOrCreateSession(params.agentId, params.sessionId);
        session.queued = params.queued ?? [];
        break;
      }

      case "bridge/session/prompt/started": {
        const params = notification.params;
        if (!params?.agentId || !params.sessionId || !projection) return;
        const session = this.getOrCreateSession(params.agentId, params.sessionId);
        const trimmed = (params.text ?? "").trim();
        const textAttachments = params.textAttachments ?? [];
        const displayText =
          trimmed ||
          (textAttachments.length ? textAttachments.map((a) => `[File ${a.name}]`).join(" ") : "");
        const userImages: AcpUserImage[] = (params.images ?? []).map((img) => ({
          data: img.data,
          mimeType: img.mimeType,
        }));
        session.projection = projection.appendAcpUserMessage(
          session.projection,
          displayText,
          userImages,
        );
        if (session.hasQuestion) session.refreshQuestions(projection);
        if (!session.title && displayText) session.title = provisionalAcpTitle(displayText);
        let lastUserId: string | undefined;
        for (let idx = session.projection.items.length - 1; idx >= 0; idx -= 1) {
          const item = session.projection.items[idx];
          if (item?.kind === "user") {
            lastUserId = item.id;
            break;
          }
        }
        const turnId = lastUserId ?? "acp-turn-" + String(Date.now());
        session.activeTurn = true;
        session.activeTurnId = turnId;
        session.turnStartedAt = Date.now();
        session.lastActivityAt = session.turnStartedAt;
        session.latestDelivery = { itemId: turnId, state: "delivered" };
        session.error = undefined;
        session.stopReason = undefined;
        session.updatedAt = session.turnStartedAt;
        this.upsertListing(params.agentId, params.sessionId, {
          title: session.title,
          updatedAt: session.updatedAt,
          running: true,
        });
        break;
      }

      case "bridge/session/turn/ended": {
        const params = notification.params;
        if (!params?.agentId || !params.sessionId || !projection) return;
        const session = this.sessions.get(acpSessionKey(params.agentId, params.sessionId));
        if (!session) return;
        session.followUpSource = params.followUpSource;
        const turnUsage = params.result?.["_meta"]?.antigravity?.turnUsage;
        if (turnUsage) {
          session.turnUsage = turnUsage;
        }
        this.#finishTurn(session, projection);
        if (params.error) {
          session.error = params.error;
          if (session.latestDelivery) {
            session.latestDelivery = {
              ...session.latestDelivery,
              state: "failed",
              error: params.error,
            };
          }
        } else {
          session.stopReason = params.result?.stopReason;
          if (session.latestDelivery) {
            session.latestDelivery = { ...session.latestDelivery, state: "read" };
          }
        }
        this.upsertListing(params.agentId, params.sessionId, {
          title: session.title,
          running: session.subagents.some((s) => s.state === "working"),
          waiting: session.projection.pendingPermissions.length,
        });
        break;
      }
    }
  }

  async attachSession(agentId: string, sessionId: string): Promise<AcpSessionState> {
    const session = this.getOrCreateSession(agentId, sessionId);
    const loadKey = acpSessionKey(agentId, sessionId);
    const pendingDetach = this.#pendingDetach.get(loadKey);
    if (pendingDetach) {
      clearTimeout(pendingDetach);
      this.#pendingDetach.delete(loadKey);
    }
    this.#attachRefs.set(loadKey, (this.#attachRefs.get(loadKey) ?? 0) + 1);

    return this.#refreshSnapshot(session);
  }

  #refreshSnapshot(session: AcpSessionState): Promise<AcpSessionState> {
    if (this.connection !== "open") return Promise.resolve(session);
    const { agentId, sessionId } = session;
    const loadKey = acpSessionKey(agentId, sessionId);
    const inFlight = this.#attachInFlight.get(loadKey);
    if (inFlight) return inFlight;

    const promise = this.#runAttachSession(agentId, sessionId, loadKey, session).finally(() => {
      if (this.#attachInFlight.get(loadKey) === promise) {
        this.#attachInFlight.delete(loadKey);
      }
    });
    this.#attachInFlight.set(loadKey, promise);
    return promise;
  }

  async #runAttachSession(
    agentId: string,
    sessionId: string,
    loadKey: string,
    session: AcpSessionState,
  ): Promise<AcpSessionState> {
    const connection = this.#connectionRevision;
    session.loading = true;
    session.error = undefined;
    try {
      const agent = this.agent(agentId);
      const cwd = session.cwd || agent?.defaultCwd || "";
      const [projection, snap] = await Promise.all([
        loadAcpProjection(),
        this.#connector.request<AcpSessionSnapshotResult>("bridge/session/snapshot", {
          agentId,
          sessionId,
          cwd,
          limit: 40,
        }),
      ]);
      if (connection !== this.#connectionRevision) return session;
      if (
        agent?.kind === "gemini" &&
        sessionId.startsWith("c_") &&
        snap?.sessionId?.startsWith("gemini-draft:")
      ) {
        this.#redirectAlias(agentId, sessionId, snap.sessionId);
        sessionId = snap.sessionId;
        session = this.getOrCreateSession(agentId, sessionId);
      } else if (this.sessions.get(loadKey) !== session) {
        return session;
      }
      const snapItems = projection.snapshotItemsToProjectedItems(snap?.items ?? []);
      const preserveOptimistic =
        snapItems.length === 0 &&
        !!session.activeTurnId &&
        session.activeTurn &&
        session.projection.items.length > 0;
      session.attached = !!snap?.attached;
      session.followUpSource = snap?.followUpSource;
      if (session.followUpSource) session.stopReason = undefined;
      session.activeTurn = !!snap?.activeTurn || preserveOptimistic;
      if (session.activeTurn) {
        session.turnStartedAt = snap?.turnStartedAt || session.turnStartedAt || Date.now();
        session.lastActivityAt =
          snap?.lastActivityAt || session.lastActivityAt || session.turnStartedAt;
      } else {
        session.activeTurnId = undefined;
        session.turnStartedAt = undefined;
      }
      session.totalItems = snap?.totalItems ?? 0;
      session.startIndex = snap?.startIndex ?? 0;
      session.hasEarlier = !!snap?.hasEarlier;
      session.runtimeActivity = snap?.activity || undefined;
      session.runtimeWorking = !!snap?.working;
      session.subagents = snap?.subagents ?? [];
      session.processes = snap?.processes ?? [];
      session.queued = snap?.queued ?? [];

      // Preserve an in-flight optimistic user message if bridge/session/snapshot
      // raced ahead of session/prompt on a newly created session.
      const items = preserveOptimistic ? session.projection.items : snapItems;
      let proj: AcpProjectionState = {
        ...createAcpProjectionState(),
        items,
        // Gemini bridge snapshots can still carry the first prompt after naming.
        title:
          (agent?.kind === "gemini" ? session.title : undefined) ??
          snap?.title ??
          session.projection.title,
        modes: snap?.modes ?? session.projection.modes,
        models: snap?.models ?? session.projection.models,
        configOptions: snap?.configOptions ?? session.projection.configOptions,
        availableCommands: snap?.availableCommands ?? session.projection.availableCommands,
        usage: snap?.usage ?? session.projection.usage,
        runtimeFlags: snap?.runtimeFlags ?? session.projection.runtimeFlags,
        seq: items.length,
      };
      for (const perm of snap?.pendingPermissions ?? []) {
        proj = projection.applyAcpPermissionRequest(proj, perm);
      }
      session.projection = session.working ? proj : projection.finalizeAcpStreaming(proj);
      session.refreshQuestions(projection);
      if (proj.title && proj.title !== session.title) {
        session.title = proj.title;
        this.upsertListing(agentId, sessionId, { title: proj.title });
      }
      if (snap?.cwd && snap.cwd !== session.cwd) {
        session.cwd = snap.cwd;
        this.upsertListing(agentId, sessionId, { cwd: snap.cwd });
      }
      this.#recordConfigHints(agentId, {
        configOptions: proj.configOptions.length ? proj.configOptions : undefined,
        modes: proj.modes,
        models: proj.models,
      });
      session.loaded = true;

      this.upsertListing(agentId, sessionId, {
        running: session.working,
        waiting: session.projection.pendingPermissions.length,
      });
    } catch (error) {
      if (connection === this.#connectionRevision && this.connection === "open") {
        session.error = errorText(error);
      }
    } finally {
      if (connection === this.#connectionRevision || !this.#attachInFlight.has(loadKey)) {
        session.loading = false;
        this.#detachIfIdle(session);
      }
    }
    return session;
  }

  async loadEarlierSession(agentId: string, sessionId: string, limit = 40): Promise<boolean> {
    const session = this.sessions.get(acpSessionKey(agentId, sessionId));
    if (!session || !session.hasEarlier || session.loadingEarlier || this.connection !== "open") {
      return false;
    }
    session.loadingEarlier = true;
    try {
      const [projection, snap] = await Promise.all([
        loadAcpProjection(),
        this.#connector.request<AcpSessionSnapshotResult>("bridge/session/snapshot", {
          agentId,
          sessionId,
          cwd: session.cwd,
          limit,
          before: session.startIndex,
        }),
      ]);
      const older = projection.snapshotItemsToProjectedItems(snap?.items ?? []);
      if (older.length > 0) {
        // Deduplicate against any live tool_call_update that arrived for an
        // unloaded historical toolCallId before pagination fetched it.
        const existingTools = new Map<string, (typeof session.projection.items)[number]>();
        const duplicateToolIds = new Set<string>();
        for (const item of session.projection.items) {
          if (item.kind === "tool_call") {
            existingTools.set(item.toolCallId, item);
          }
        }
        const mergedOlder = older.map((item) => {
          if (item.kind === "tool_call" && existingTools.has(item.toolCallId)) {
            duplicateToolIds.add(item.toolCallId);
            return existingTools.get(item.toolCallId)!;
          }
          return item;
        });
        const remaining = duplicateToolIds.size
          ? session.projection.items.filter(
              (item) => !(item.kind === "tool_call" && duplicateToolIds.has(item.toolCallId)),
            )
          : session.projection.items;
        session.projection = {
          ...session.projection,
          items: [...mergedOlder, ...remaining],
        };
        session.refreshQuestions(projection);
      }
      session.startIndex = snap?.startIndex ?? 0;
      session.totalItems = snap?.totalItems ?? session.totalItems;
      session.hasEarlier = !!snap?.hasEarlier;
      return older.length > 0;
    } catch (error) {
      if (this.connection === "open") {
        session.error = errorText(error);
      }
      return false;
    } finally {
      session.loadingEarlier = false;
    }
  }

  detachSession(agentId: string, sessionId: string): void {
    const key = acpSessionKey(agentId, sessionId);
    const nextRefs = Math.max(0, (this.#attachRefs.get(key) ?? 0) - 1);
    if (nextRefs > 0) {
      this.#attachRefs.set(key, nextRefs);
      return;
    }
    this.#attachRefs.set(key, 0);
    const prev = this.#pendingDetach.get(key);
    if (prev) clearTimeout(prev);
    // Defer detach briefly so Svelte effect re-runs or {#key} remounts for the
    // same session do not send a spurious detach while session/load is in flight.
    const timer = setTimeout(() => {
      this.#pendingDetach.delete(key);
      const session = this.sessions.get(key);
      if (session) this.#detachIfIdle(session);
      else this.#attachRefs.delete(key);
    }, 25);
    this.#pendingDetach.set(key, timer);
  }

  #finishTurn(session: AcpSessionState, projection: AcpProjectionModule): void {
    session.projection = projection.finalizeAcpStreaming(session.projection);
    session.activeTurn = false;
    session.activeTurnId = undefined;
    session.turnStartedAt = undefined;
    session.listedRunning = false;
    session.runtimeWorking = false;
    session.runtimeActivity = undefined;
    this.#detachIfIdle(session);
  }

  #detachIfIdle(session: AcpSessionState): void {
    // Only subscribers receive the reply that marks a background thread unread.
    const { agentId, sessionId } = session;
    const key = acpSessionKey(agentId, sessionId);
    if (this.#attachRefs.get(key) !== 0 || this.#pendingDetach.has(key)) return;
    if (session.loading || session.activeTurn) return;
    this.#attachRefs.delete(key);
    session.attached = false;
    if (this.connection !== "open") return;
    void this.#connector.request("bridge/session/detach", { agentId, sessionId }).catch(() => {});
  }

  #buildPromptPayload(
    text: string,
    images: AcpDraftImage[] = [],
    textAttachments: AcpDraftTextAttachment[] = [],
    files: AcpContentBlock[] = [],
  ): { trimmed: string; blocks: AcpContentBlock[]; userImages: AcpUserImage[] } | undefined {
    const trimmed = text.trim();
    if (!trimmed && !images.length && !textAttachments.length && !files.length) return undefined;

    const textParts: string[] = [];
    if (trimmed) textParts.push(trimmed);
    for (const att of textAttachments) {
      const header =
        att.source !== undefined
          ? att.source
            ? `Selected excerpt (${att.name} from ${att.source}):`
            : `Selected excerpt (${att.name}):`
          : `Attached file (${att.name}):`;
      textParts.push(`${header}\n${att.text}`);
    }
    const blocks: AcpContentBlock[] = [];
    if (textParts.length) {
      blocks.push({ type: "text", text: textParts.join("\n\n") });
    }
    const userImages: AcpUserImage[] = [];
    for (const img of images) {
      blocks.push({ type: "image", data: img.data, mimeType: img.mimeType });
      userImages.push({ data: img.data, mimeType: img.mimeType });
    }
    blocks.push(...files);
    return { trimmed, blocks, userImages };
  }

  async queuePrompt(
    agentId: string,
    sessionId: string,
    text: string,
    images: AcpDraftImage[] = [],
    textAttachments: AcpDraftTextAttachment[] = [],
    files: AcpContentBlock[] = [],
  ): Promise<void> {
    const built = this.#buildPromptPayload(text, images, textAttachments, files);
    if (!built) return;
    const session = this.getOrCreateSession(agentId, sessionId);
    const res = await this.#connector.request<AcpQueueAddResult>("bridge/session/queue/add", {
      agentId,
      sessionId,
      text: built.trimmed,
      ...(images.length ? { images } : {}),
      ...(textAttachments.length ? { textAttachments } : {}),
      prompt: built.blocks,
    });
    session.queued = res?.queued ?? [];
  }

  async takeQueuedPrompt(
    agentId: string,
    sessionId: string,
    id: string,
  ): Promise<AcpQueuedMessage | undefined> {
    const session = this.getOrCreateSession(agentId, sessionId);
    const res = await this.#connector.request<AcpQueueTakeResult>("bridge/session/queue/take", {
      agentId,
      sessionId,
      id,
    });
    session.queued = res?.queued ?? [];
    return res?.item;
  }

  async steerQueuedPrompt(agentId: string, sessionId: string, id: string): Promise<void> {
    const session = this.getOrCreateSession(agentId, sessionId);
    const res = await this.#connector.request<AcpQueueSteerResult>("bridge/session/queue/steer", {
      agentId,
      sessionId,
      id,
    });
    session.queued = res?.queued ?? [];
  }

  async sendPrompt(
    agentId: string,
    sessionId: string,
    text: string,
    images: AcpDraftImage[] = [],
    textAttachments: AcpDraftTextAttachment[] = [],
    files: AcpContentBlock[] = [],
    followUpSource?: string,
  ): Promise<void> {
    const session = this.getOrCreateSession(agentId, sessionId);
    const built = this.#buildPromptPayload(text, images, textAttachments, files);
    if (!built) return;
    const { trimmed, blocks, userImages } = built;

    const projection = await loadAcpProjection();
    if (followUpSource && session.followUpSource !== followUpSource)
      throw new Error("This follow-up is no longer available.");
    session.followUpSource = undefined;
    const displayText =
      trimmed ||
      (textAttachments.length ? textAttachments.map((a) => `[File ${a.name}]`).join(" ") : "");
    session.projection = projection.appendAcpUserMessage(
      session.projection,
      displayText,
      userImages,
    );
    if (session.hasQuestion) session.refreshQuestions(projection);
    if (!session.title && displayText) session.title = provisionalAcpTitle(displayText);
    let lastUserId: string | undefined;
    for (let idx = session.projection.items.length - 1; idx >= 0; idx -= 1) {
      const item = session.projection.items[idx];
      if (item?.kind === "user") {
        lastUserId = item.id;
        break;
      }
    }
    const turnId = lastUserId ?? "acp-turn-" + String(Date.now());
    session.activeTurn = true;
    session.activeTurnId = turnId;
    session.turnStartedAt = Date.now();
    session.lastActivityAt = session.turnStartedAt;
    session.latestDelivery = { itemId: turnId, state: "sending" };
    session.error = undefined;
    session.stopReason = undefined;
    const startedAt = Date.now();
    session.updatedAt = startedAt;
    const sentRow = this.upsertListing(agentId, sessionId, {
      title: session.title,
      updatedAt: startedAt,
      running: true,
    });
    const sentStateId = sentRow?.stateId ?? acpThreadStateId(agentId, sessionId);
    hub.focusThread(this.machine.id, sentStateId, sentRow?.thread);
    void hub.markRead(this.machine.id, sentStateId, sentRow?.thread, true);

    // Let Composer clear its draft only after the socket accepts the
    // prompt. The reply can take the whole turn, so handle it separately.
    return new Promise<void>((resolve, reject) => {
      let dispatched = false;
      const onSent = () => {
        dispatched = true;
        if (
          session.latestDelivery?.itemId === turnId &&
          session.latestDelivery.state === "sending"
        ) {
          session.latestDelivery = { itemId: turnId, state: "delivered" };
        }
        resolve();
      };
      void this.#connector
        .request<AcpPromptResult>(
          "session/prompt",
          {
            ...(followUpSource && { followUpSource }),
            agentId,
            sessionId,
            prompt: blocks,
          },
          { onSent },
        )
        .then(
          (result) => {
            resolve();
            const turnUsage = result?.["_meta"]?.antigravity?.turnUsage;
            if (turnUsage) {
              session.turnUsage = turnUsage;
            }
            if (session.latestDelivery?.itemId === turnId) {
              session.latestDelivery = { itemId: turnId, state: "read" };
            }
            if (session.activeTurnId !== turnId) return;
            this.#finishTurn(session, projection);
            session.stopReason = result?.stopReason;
            this.upsertListing(agentId, sessionId, {
              title: session.title,
              running: session.subagents.some((s) => s.state === "working"),
            });
          },
          (error) => {
            if (!dispatched) reject(error);
            if (session.activeTurnId !== turnId) return;
            // The bridge owns a dispatched prompt even after this socket dies.
            // Clear only the optimistic ID; the next snapshot settles the turn.
            if (dispatched && error instanceof TransportError && error.kind === "network") {
              session.activeTurnId = undefined;
              return;
            }
            this.#finishTurn(session, projection);
            session.error = errorText(error, true);
            session.latestDelivery = {
              itemId: turnId,
              state: "failed",
              error: session.error,
            };
            this.upsertListing(agentId, sessionId, {
              running: session.subagents.some((s) => s.state === "working"),
            });
          },
        );
    });
  }

  async cancelTurn(agentId: string, sessionId: string): Promise<void> {
    const session = this.sessions.get(acpSessionKey(agentId, sessionId));
    try {
      await this.#connector.request("session/cancel", { agentId, sessionId });
      if (session) {
        const projection = acpProjection ?? (await loadAcpProjection());
        this.#finishTurn(session, projection);
        session.stopReason = "cancelled";
        if (
          session.latestDelivery &&
          (session.latestDelivery.state === "sending" ||
            session.latestDelivery.state === "delivered")
        ) {
          session.latestDelivery = {
            ...session.latestDelivery,
            state: "failed",
            error: "Cancelled",
          };
        }
        this.upsertListing(agentId, sessionId, {
          running: session.subagents.some((s) => s.state === "working"),
          waiting: session.projection.pendingPermissions.length,
        });
      }
    } catch (error) {
      if (session) session.error = errorText(error, true);
    }
  }

  async setMode(agentId: string, sessionId: string, modeId: string): Promise<void> {
    const session = this.getOrCreateSession(agentId, sessionId);
    try {
      await this.#connector.request("session/set_mode", {
        agentId,
        sessionId,
        modeId,
      });
      const nextConfigOptions = session.projection.configOptions.map((opt) =>
        opt.category === "mode" || opt.id === "mode" ? { ...opt, currentValue: modeId } : opt,
      );
      session.projection = {
        ...session.projection,
        modes: { ...session.projection.modes, currentModeId: modeId },
        configOptions: nextConfigOptions,
      };
    } catch (error) {
      session.error = errorText(error, true);
    }
  }

  async setConfigOption(
    agentId: string,
    sessionId: string,
    configId: string,
    value: string,
  ): Promise<void> {
    const session = this.getOrCreateSession(agentId, sessionId);
    try {
      const result = await this.#connector.request<{
        configOptions?: AcpConfigOption[];
      }>("session/set_config_option", { agentId, sessionId, configId, value });
      const nextOptions = result?.configOptions?.length
        ? result.configOptions
        : session.projection.configOptions.map((opt) =>
            opt.id === configId ? { ...opt, currentValue: value } : opt,
          );
      const modeOpt = nextOptions.find((opt) => opt.category === "mode" || opt.id === "mode");
      session.projection = {
        ...session.projection,
        configOptions: nextOptions,
        ...(modeOpt?.currentValue
          ? {
              modes: {
                ...session.projection.modes,
                currentModeId: modeOpt.currentValue,
              },
            }
          : {}),
      };
      this.#recordConfigHints(agentId, { configOptions: nextOptions });
    } catch (error) {
      session.error = errorText(error, true);
    }
  }

  async respondPermission(
    agentId: string,
    sessionId: string,
    requestId: string,
    optionId: string,
  ): Promise<string | undefined> {
    const session = this.sessions.get(acpSessionKey(agentId, sessionId));
    try {
      const [projection] = await Promise.all([
        loadAcpProjection(),
        this.#connector.request("bridge/permission/respond", {
          requestId,
          outcome: { outcome: "selected", optionId },
        }),
      ]);
      if (session) {
        session.projection = projection.applyAcpPermissionResolved(session.projection, requestId);
        this.upsertListing(agentId, sessionId, {
          waiting: session.projection.pendingPermissions.length,
        });
      }
      return undefined;
    } catch (error) {
      return errorText(error, true);
    }
  }

  async createAndSend(
    agentId: string,
    cwd: string,
    text: string,
    images: AcpDraftImage[] = [],
    options?: {
      textAttachments?: AcpDraftTextAttachment[];
      files?: AcpContentBlock[];
      modeId?: string;
      accountId?: string;
      geminiContext?: boolean;
      configSelections?: Record<string, string>;
    },
  ): Promise<{ sessionId: string } | { error: string }> {
    try {
      const created = await this.#connector.request<AcpSessionNewResult>("session/new", {
        agentId,
        cwd,
        mcpServers: [],
        ...(options?.geminiContext === false ? { geminiContext: false } : {}),
        ...(options?.accountId ? { accountId: options.accountId } : {}),
      });
      if (!created?.sessionId) {
        return { error: "ACP agent did not return a session ID." };
      }
      if (options?.geminiContext === false && created.geminiContext !== false) {
        return { error: "Update the Gemini connector to start a chat without Mekugi context." };
      }
      const sessionId = created.sessionId;
      const now = Date.now();
      const title = provisionalAcpTitle(text);
      const session = this.getOrCreateSession(agentId, sessionId, {
        title,
        cwd,
        updatedAt: now,
      });
      session.loaded = true;
      session.attached = true;
      session.hasEarlier = false;
      session.startIndex = 0;
      session.totalItems = 0;
      session.projection = {
        ...session.projection,
        ...(created.modes ? { modes: created.modes } : {}),
        ...(created.models ? { models: created.models } : {}),
        ...(created.configOptions ? { configOptions: created.configOptions } : {}),
        ...(created.runtimeFlags ? { runtimeFlags: created.runtimeFlags } : {}),
      };
      this.#recordConfigHints(agentId, created);

      if (options?.modeId && options.modeId !== created.modes?.currentModeId) {
        await this.setMode(agentId, sessionId, options.modeId);
      }
      if (options?.configSelections) {
        for (const [configId, value] of Object.entries(options.configSelections)) {
          if (!value) continue;
          const current = session.projection.configOptions.find((o) => o.id === configId);
          if (!current || current.currentValue !== value) {
            await this.setConfigOption(agentId, sessionId, configId, value);
          }
        }
      }

      this.upsertListing(agentId, sessionId, {
        title,
        cwd,
        updatedAt: now,
        running: true,
      });
      await this.sendPrompt(
        agentId,
        sessionId,
        text,
        images,
        options?.textAttachments,
        options?.files,
      );
      selectAcp(this.machine.id, agentId, sessionId);
      return { sessionId };
    } catch (error) {
      return { error: errorText(error, true) };
    }
  }

  localTitle(agentId: string, alias: string | undefined) {
    if (!alias) return;
    const agent = this.agent(agentId);
    if (agent && agent.kind !== "gemini" && !agent.agentCapabilities?.sessionCapabilities?.setTitle)
      return alias;
  }

  async forkSession(
    agentId: string,
    sessionId: string,
    cwd?: string,
  ): Promise<{ id: string } | { error: string }> {
    try {
      const branch = await this.#connector.request<AcpSessionNewResult>("session/fork", {
        agentId,
        sessionId,
        cwd,
        mcpServers: [],
      });
      if (!branch?.sessionId || branch.sessionId === sessionId)
        return { error: "The agent did not return a new thread." };
      this.upsertListing(agentId, branch.sessionId, { cwd, updatedAt: Date.now() });
      return { id: branch.sessionId };
    } catch (error) {
      return { error: errorText(error, true) };
    }
  }

  async renameSession(
    agentId: string,
    sessionId: string,
    title: string,
  ): Promise<string | undefined> {
    try {
      const result = await this.#connector.request<{ title?: string }>("session/set_title", {
        agentId,
        sessionId,
        title,
      });
      // List-only clients are not subscribed to session_info_update.
      const key = this.#rowKey(agentId, sessionId);
      const saved = result?.title ?? title;
      const active = this.sessions.get(acpSessionKey(agentId, sessionId));
      if (active && this.agent(agentId)?.kind === "gemini") active.title = saved;
      if (this.rows.some((row) => row.key === key))
        this.upsertListing(agentId, sessionId, { title: saved });
    } catch (error) {
      return errorText(error, true);
    }
  }

  async closeSession(agentId: string, sessionId: string): Promise<string | undefined> {
    try {
      await this.#connector.request("session/close", { agentId, sessionId });
      const key = acpSessionKey(agentId, sessionId);
      this.sessions.delete(key);
      const rowKey = this.#rowKey(agentId, sessionId);
      this.rows = this.rows.filter((r) => r.key !== rowKey);
      const stateId = acpThreadStateId(agentId, sessionId);
      if (this.agent(agentId)?.kind === "gemini")
        void hub.forgetThreadState(this.machine.id, stateId);
      if (
        view.machine === this.machine.id &&
        view.acpAgent === agentId &&
        view.acpSession === sessionId
      ) {
        compose(this.machine.id, hub.allMachines || undefined, undefined, false);
      }
      return undefined;
    } catch (error) {
      return errorText(error, true);
    }
  }

  async stopProcess(
    agentId: string,
    sessionId: string,
    mcpSessionId: string,
    processId: string,
  ): Promise<string | undefined> {
    try {
      await this.#connector.request("bridge/process/stop", {
        agentId,
        sessionId,
        mcpSessionId,
        processId,
      });
      return undefined;
    } catch (error) {
      return errorText(error, true);
    }
  }

  markdownImage(agentId: string, sessionId: string, path: string, signal: AbortSignal) {
    return this.#connector.fetchMarkdownImage(agentId, sessionId, path, signal);
  }

  loadFigure(figureId: string): void {
    const shouldFetch = untrack(() => {
      const existing = this.figures.get(figureId);
      if (existing?.status === "ready" || this.#figureInFlight.has(figureId)) return false;
      this.figures.set(figureId, { status: "loading" });
      return true;
    });
    if (!shouldFetch) return;
    const req = this.#connector
      .fetchFigure(figureId)
      .then((raw) => {
        this.figures.set(figureId, { status: "ready", raw });
      })
      .catch((error) => {
        this.figures.set(figureId, {
          status: "error",
          error: errorText(error),
        });
      })
      .finally(() => {
        this.#figureInFlight.delete(figureId);
      });
    this.#figureInFlight.set(figureId, req);
  }
}

class AcpStore {
  machines = new SvelteMap<string, AcpMachineState>();

  syncMachines(machines: readonly Machine[]): void {
    if (typeof WebSocket !== "function") return;
    const snapshots = machines.map((machine) => ({
      machine,
      id: machine.id,
      connection: machine.connection,
      info: machine.info,
    }));
    untrack(() => {
      const activeIds = new Set(snapshots.map((s) => s.id));
      for (const [id, state] of this.machines) {
        if (!activeIds.has(id)) {
          state.close();
          this.machines.delete(id);
        }
      }
      for (const { machine, id, info } of snapshots) {
        const existing = this.machines.get(id);
        if (!info) continue;
        if (!existing) {
          const state = new AcpMachineState(machine);
          this.machines.set(id, state);
          state.start();
        } else {
          const token = machine.saved().token;
          if (token && token !== existing.token) {
            existing.authorize(token);
          }
        }
      }
    });
  }

  forMachine(machineId: string): AcpMachineState | undefined {
    return this.machines.get(machineId);
  }

  isOpen(machineId: string): boolean {
    return this.machines.get(machineId)?.connection === "open";
  }

  readyAgents(machineId: string): AcpAgentInfo[] {
    return this.machines.get(machineId)?.readyAgents ?? [];
  }

  wakeupFor(machineId: string, agentId: string, sessionId: string): number | undefined {
    return this.machines.get(machineId)?.wakeups[`${agentId}:${sessionId}`];
  }

  usageSources(machines: readonly Machine[]): AcpMachineUsageSource[] {
    const out: AcpMachineUsageSource[] = [];
    for (const machine of machines) {
      const state = this.machines.get(machine.id);
      if (!state) continue;
      out.push({
        machineId: machine.id,
        open: state.connection === "open",
        loading: state.agentUsageLoading,
        agents: [...state.agentUsage.values()],
      });
    }
    return out;
  }

  listedRows(machines: readonly Machine[]): AcpListedRow[] {
    const out: AcpListedRow[] = [];
    for (const machine of machines) {
      const state = this.machines.get(machine.id);
      if (!state?.rows.length) continue;
      for (const row of state.rows) {
        const card = hub.threadState(machine.id, row.stateId);
        if (card?.archived || undo.isHidden(threadUndoKey(machine.id, row.stateId))) continue;
        const title = state.localTitle(row.agentId, card?.alias);
        const wakeAt = this.wakeupFor(machine.id, row.agentId, row.sessionId);
        const session = state.sessions.get(acpSessionKey(row.agentId, row.sessionId));
        let thread = title ? { ...row.thread, title } : row.thread;
        if (!thread.waiting && session?.hasQuestion) {
          thread = {
            ...thread,
            waiting: 1,
            status: {
              ...thread.status,
              activeFlags: ["waitingOnUserInput"],
              text: "Waiting for input",
            },
          };
        }
        out.push(thread !== row.thread || wakeAt != null ? { ...row, thread, wakeAt } : row);
      }
    }
    return out;
  }

  sessionLink(machineId: string, agentId: string, sessionId: string): string {
    return selectionHash({
      machine: machineId,
      acpAgent: agentId,
      acpSession: sessionId,
      allMachines: hub.allMachines,
    });
  }

  async syncSessions(force = false): Promise<void> {
    await Promise.all(
      [...this.machines.values()]
        .filter((state) => state.connection === "open")
        .map((state) => state.refreshSessions(force)),
    );
  }

  focusSession(machineId: string, agentId: string, sessionId: string, listing?: Listed): void {
    const stateId = acpThreadStateId(agentId, sessionId);
    const thread =
      listing ??
      this.forMachine(machineId)?.rows.find(
        (r) => r.agentId === agentId && r.sessionId === sessionId,
      )?.thread;
    hub.focusThread(machineId, stateId, thread);
  }
}

export const acp = new AcpStore();
