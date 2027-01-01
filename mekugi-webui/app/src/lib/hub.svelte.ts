import { GEMINI_WEB, type GeminiAccount, type GeminiSyncRequest } from "./protocol";
import { promptNeed, type Need } from "./attention";
import { threadUndoKey, undo } from "./undo.svelte";
import { SvelteMap } from "svelte/reactivity";
import type {
  GetAccountRateLimitsResponse,
  InitializeResponse,
  Listed,
  Model,
  ModelListResponse,
  ProfileListResponse,
  ProfileSummary,
  RateLimitSnapshot,
  RemoteHumanMethod,
  RequestId,
  ResourceRequest,
  ServerNotification,
  SecretRequest,
  ServerRequest,
  Start,
  Status,
  Thread,
  ThreadListParams,
  ThreadListResponse,
  ThreadStartParams,
  ThreadStartResponse,
  ThreadStatus,
} from "./protocol";
import {
  Connector,
  TransportError,
  selectionHash,
  errorText,
  newIdentity,
  type Connection,
  type DictationRequest,
  type RequestOptions,
  type ResourceKind,
} from "./transport";
import type { InitialInput, PendingAttachment } from "./attachments";
import {
  clearCachedCodexUsage,
  clearCachedMachineUsage,
  extractRateLimitSnapshot,
  isRateLimitsUnsupportedError,
  loadCachedCodexUsage,
  mergeRateLimitSnapshot,
  RATE_LIMIT_POLL_INTERVAL_MS,
  saveCachedCodexUsage,
} from "./usage";
import { compose, select, view } from "./view.svelte";

type SavedMachine = { id: string; label: string; endpoint: string; token: string };
export type UnreadPosition = { turnId?: string; itemId?: string; after?: number };
export type ThreadCardState = {
  machineId: string;
  threadId: string;
  pinned?: boolean;
  unpinned?: boolean;
  archived?: boolean;
  alias?: string;
  readAt?: number;
  // Compare the machine's update time with its own clock, even if the browser is ahead.
  readUpdatedAt?: number;
  stateKey?: string;
  unread?: boolean;
  firstUnread?: UnreadPosition;
};
type ThreadStatePatch = Partial<
  Pick<
    ThreadCardState,
    | "pinned"
    | "unpinned"
    | "archived"
    | "alias"
    | "readAt"
    | "readUpdatedAt"
    | "stateKey"
    | "unread"
    | "firstUnread"
  >
> & { expectedReadAt?: number };
type QueuedThreadWrite = { delete: true } | { delete: false; patch: ThreadStatePatch };
type ListingChange =
  | Listed
  | Partial<
      Pick<
        Listed,
        "title" | "description" | "workspace" | "status" | "waiting" | "updated" | "nativeReceipt"
      >
    >
  | null;
const lastMachineKey = "mekugi.last-machine.v1";
const machinesEndpoint = "/api/machines";
const threadStatesEndpoint = "/api/threads/state";

export function threadStateKey(thread: Pick<Listed, "status" | "waiting">): string {
  if (thread.status.alert) return "alert";
  if (thread.waiting) return "waiting";
  return thread.status.running ? "running" : "idle";
}

export function threadStateId(machineId: string, threadId: string): string {
  return machineId + "\0" + threadId;
}

export function isThreadUnread(_thread: Listed, state?: ThreadCardState): boolean {
  return !!state?.unread;
}

function isDocumentFocused(): boolean {
  if (typeof document === "undefined") return false;
  return !document.hidden && (typeof document.hasFocus !== "function" || document.hasFocus());
}
const threadListBaseParams: ThreadListParams = {
  limit: 100,
  archived: false,
  compact: true,
  useStateDbOnly: true,
  modelProviders: [],
  sourceKinds: [
    "cli",
    "vscode",
    "exec",
    "appServer",
    "subAgent",
    "subAgentReview",
    "subAgentCompact",
    "subAgentThreadSpawn",
    "subAgentOther",
    "unknown",
  ],
};

function insertListingInOrder(current: Listed[], listed: Listed): Listed[] {
  const next = current.slice();
  if (listed.started === undefined) {
    next.unshift(listed);
    return next;
  }
  let sawStarted = false;
  for (let i = 0; i < next.length; i++) {
    const started = next[i].started;
    if (started === undefined) continue;
    sawStarted = true;
    if (started < listed.started) {
      next.splice(i, 0, listed);
      return next;
    }
  }
  if (sawStarted) next.push(listed);
  else next.unshift(listed);
  return next;
}

export function threadStatusToStatus(status: ThreadStatus): Status {
  switch (status.type) {
    case "active": {
      const waitingApproval = status.activeFlags.includes("waitingOnApproval");
      const waitingInput = status.activeFlags.includes("waitingOnUserInput");
      const waitingReminder = status.activeFlags.includes("waitingOnReminder");
      return {
        running: true,
        ...(status.activeFlags.length ? { activeFlags: status.activeFlags } : {}),
        text: waitingApproval
          ? "Waiting for approval"
          : waitingInput
            ? "Waiting for input"
            : waitingReminder
              ? "Sleeping"
              : "Working",
      };
    }
    case "systemError":
      return { running: false, alert: true, text: "System error" };
    case "idle":
      return { running: false, text: "Idle" };
    case "notLoaded":
      return { running: false };
  }
}

function listedActivity(status: ThreadStatus): Pick<Listed, "status" | "waiting"> {
  const waiting =
    status.type === "active" &&
    (status.activeFlags.includes("waitingOnApproval") ||
      status.activeFlags.includes("waitingOnUserInput"))
      ? 1
      : undefined;
  return { status: threadStatusToStatus(status), waiting };
}

// List pages and live notifications can arrive in either order. A partial
// update must not erase the last timestamp supplied for this thread.
function mergeListing(listed: Listed, change: NonNullable<ListingChange>): Listed {
  const next = "id" in change ? change : { ...listed, ...change };
  return listed.updated && listed.updated > (next.updated ?? 0)
    ? { ...next, updated: listed.updated }
    : next;
}

const stripTrailingTitlePunct = (s: string) =>
  s
    .trim()
    .replace(/[.!?:;,。！？]+$/, "")
    .trim();

export function provisionalTitle(preview: string | null | undefined): string | undefined {
  if (!preview) return undefined;
  const collapsed = stripTrailingTitlePunct(
    preview
      .replace(/```[\s\S]*?```/g, " ")
      .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
      .split(/\r?\n/)
      .map((line) => line.replace(/^\s*(?:>+\s*|#+\s+|[-*+]\s+)+/, ""))
      .join(" ")
      .replace(/[`~]/g, " ")
      .replace(/\*\*|__/g, "")
      .replace(/\s+/g, " "),
  );
  return collapsed
    ? stripTrailingTitlePunct(Array.from(collapsed).slice(0, 60).join("")) || undefined
    : undefined;
}

function threadToListed(thread: Thread, page?: ThreadListResponse): Listed {
  return {
    nativeReceipt: page?.readStates?.[thread.id],
    id: thread.id,
    modelProvider: thread.modelProvider,
    capabilities: thread.capabilities,
    title: thread.name || provisionalTitle(thread.preview) || undefined,
    description: thread.description || undefined,
    workspace: thread.cwd || undefined,
    branch: thread.gitInfo?.branch || undefined,
    started: thread.createdAt ? thread.createdAt * 1000 : undefined,
    updated:
      thread.updatedAt > 0 && Number.isFinite(thread.updatedAt)
        ? thread.updatedAt * 1000
        : undefined,
    ...listedActivity(thread.status),
  };
}

// Side answers and Guardian approval reviewers are internal threads owned by a parent.
const internalThreadSources = [
  "mekugi_btw",
  "mekugi_side",
  "mekugi_side_question",
  "guardian_review",
];

function standaloneThread(thread: Thread): boolean {
  if (internalThreadSources.includes(thread.threadSource ?? "")) return false;
  // Stored reviewers can arrive with a null or generic threadSource.
  const source = thread.source;
  if (!source || typeof source !== "object" || !("subAgent" in source)) return true;
  const sub = source.subAgent;
  return typeof sub !== "object" || !("other" in sub) || sub.other !== "guardian";
}

export class Machine {
  readonly id: string;
  readonly label: string;
  readonly endpoint: string;
  sessions = $state.raw<Listed[] | undefined>();
  #questions = $state.raw<ReadonlySet<string>>(new Set());
  #prompts = $state.raw<ReadonlyMap<string, Need[]>>(new Map());
  rows = $derived(
    (this.sessions ?? []).map((thread) => ({
      thread: this.#withAttention(thread),
      owner: this,
      key: `${this.id.length}:${this.id}${thread.id}`,
    })),
  );
  #withAttention(thread: Listed): Listed {
    const prompt = this.#prompts.get(thread.id)?.at(-1);
    if ((!prompt && !this.#questions.has(thread.id)) || thread.waiting || thread.status.alert)
      return thread;
    const text = prompt?.kind === "approval" ? "Waiting for approval" : "Waiting for input";
    return { ...thread, waiting: 1, status: { ...thread.status, text } };
  }

  // A status or async snapshot can precede the request, or be all we get
  // for a background thread. Prefer the request but keep simultaneous needs.
  needs(thread: Listed): Need[] {
    const needs = [...(this.#prompts.get(thread.id) ?? [])];
    const flags = thread.status.activeFlags;
    if (
      (this.#questions.has(thread.id) || flags?.includes("waitingOnUserInput")) &&
      !needs.some((need) => need.kind === "question")
    )
      needs.push({ kind: "question", label: "Question" });
    if (flags?.includes("waitingOnApproval") && !needs.some((need) => need.kind === "approval"))
      needs.push({ kind: "approval", label: "Approval needed" });
    return needs;
  }

  refreshing = $state(false);
  listError = $state(false);
  // Unsent first messages, including machine paths, stay on their original target.
  draft = $state<{
    text: string;
    items: PendingAttachment[];
    skills?: InitialInput["skills"];
    geminiContext?: boolean;
    geminiAccount?: string;
    geminiModel?: string;
    geminiMode?: "work" | "chat";
    geminiEffort?: string;
    workspace?: string;
    profile?: string;
    model?: string;
    effort?: string;
  }>({ text: "", items: [] });
  cachedProfiles?: ProfileSummary[];
  gemini = $state.raw<{
    saved: Pick<GeminiAccount, "id" | "email">[];
    catalog?: ModelListResponse;
    error?: string;
  }>();
  #geminiRead?: AbortController;
  cachedModels = new Map<string, { models: Model[]; defaultModel: string }>();
  wakeups = $state.raw<Record<string, number>>({});
  connection = $state<Connection>("connecting");
  error = $state<string | undefined>();
  info = $state.raw<InitializeResponse | undefined>();
  rateLimits = $state.raw<RateLimitSnapshot | undefined>();
  rateLimitsLoading = $state(false);
  rateLimitsUpdatedAt = $state<number | undefined>();
  #connector: Connector;
  #token: string;
  #stop?: () => void;
  #stopNotifications?: () => void;
  #threadRefresh?: { controller: AbortController; changes: Map<string, ListingChange> };
  #rateLimitsController?: AbortController;
  #rateLimitsPollTimer?: ReturnType<typeof setInterval>;
  #rateLimitsUnsupported = false;
  #rateLimitsPushed = false;
  #unarchiveReads = new Map<string, AbortController>();
  // Keep fresh starts private until the first turn. A null entry protects
  // a visible live session until thread/list catches up.
  #liveStarts = new Map<string, Listed | null>();
  #hasFullList = false;
  #lastUpdatedAt?: number;
  #lastSyncedAt = 0;
  #openListeners = new Set<(info: InitializeResponse) => void>();

  constructor(label: string, endpoint: string, token: string, id = newIdentity()) {
    this.id = id;
    this.label = label.trim();
    if (!this.label) throw new Error("Enter a machine label.");
    this.#connector = new Connector(endpoint, token, (pending, resolved) => {
      const prompts = new Map<string, Need[]>();
      for (const request of pending) {
        const { threadId } = request.params;
        const needs = prompts.get(threadId) ?? [];
        needs.push({ ...promptNeed(request), requestId: request.id });
        prompts.set(threadId, needs);
      }
      this.#prompts = prompts;
      if (!resolved) return;
      // The status broadcast may lag behind our response or another client's.
      const { threadId } = resolved.params;
      const flags = this.sessions?.find((thread) => thread.id === threadId)?.status.activeFlags;
      const flag =
        resolved.method === "item/tool/requestUserInput" ||
        resolved.method === "shellGuard/requestSecret"
          ? "waitingOnUserInput"
          : "waitingOnApproval";
      if (flags?.includes(flag)) {
        this.#changeListing(
          threadId,
          listedActivity({ type: "active", activeFlags: flags.filter((value) => value !== flag) }),
        );
      }
    });
    this.endpoint = this.#connector.endpoint;
    this.#token = token.trim();
    const cached = loadCachedCodexUsage(this.id);
    if (cached) {
      this.rateLimits = cached.rateLimits;
      this.rateLimitsUpdatedAt = cached.updatedAt;
    }
  }

  // A connector must opt in before it can receive cookies. The default
  // selection and quota order belong to the native provider, not the UI.
  async syncGemini(params: GeminiSyncRequest = {}) {
    if (this.connection !== "open" || (!this.gemini && (params.cookies || params.clear))) {
      throw new Error("Connect a Gemini-enabled machine first.");
    }
    const { accounts, synced } = await this.resource<{
      accounts: Pick<GeminiAccount, "id" | "email">[];
      synced: string[];
    }>("gemini/accounts", params);
    if (this.connection !== "open") return [];
    this.#geminiRead?.abort();
    this.gemini = { saved: accounts, catalog: accounts.length ? this.gemini?.catalog : undefined };
    if (accounts.length) await this.refreshGemini();
    return synced;
  }

  async refreshGemini() {
    const current = this.gemini;
    if (!current?.saved.length || this.connection !== "open") return;
    this.#geminiRead?.abort();
    const request = new AbortController();
    this.#geminiRead = request;
    try {
      const catalog = await this.request<ModelListResponse>(
        "model/list",
        { modelProvider: GEMINI_WEB, includeHidden: false },
        { signal: request.signal },
      );
      if (!request.signal.aborted) this.gemini = { saved: current.saved, catalog };
    } catch (error) {
      if (!request.signal.aborted) this.gemini = { ...current, error: errorText(error) };
    }
  }

  dictate(target: DictationRequest) {
    return this.#connector.dictate(target);
  }

  saved(): SavedMachine {
    return { id: this.id, label: this.label, endpoint: this.endpoint, token: this.#token };
  }

  request<T>(method: RemoteHumanMethod, params?: unknown, options?: RequestOptions): Promise<T> {
    return this.#connector.request<T>(method, params, options);
  }

  resource<T>(kind: ResourceKind, params: ResourceRequest, options?: RequestOptions): Promise<T> {
    return this.#connector.resource<T>(kind, params, options);
  }

  onNotification(listener: (notification: ServerNotification) => void): () => void {
    return this.#connector.onNotification(listener);
  }

  onServerRequest(listener: (request: ServerRequest) => void): () => void {
    return this.#connector.onServerRequest(listener);
  }

  retireThreadPrompts(threadId: string, done: Promise<void>): void {
    this.#connector.retireThreadPrompts(threadId, done);
  }

  onOpen(listener: (info: InitializeResponse) => void): () => void {
    this.#openListeners.add(listener);
    return () => this.#openListeners.delete(listener);
  }

  respondSecret(request: SecretRequest, secret: string | null): boolean {
    return this.#connector.respondSecret(request, secret);
  }

  respond(id: RequestId, result: unknown): void {
    this.#connector.respond(id, result);
  }

  respondError(id: RequestId, code: number, message: string): void {
    this.#connector.respondError(id, code, message);
  }

  async refreshThreads(silent = false): Promise<void> {
    this.#threadRefresh?.controller.abort();
    const controller = new AbortController();
    const changes = new Map<string, ListingChange>();
    this.#threadRefresh = { controller, changes };
    if (!silent) this.refreshing = true;
    try {
      const all = new Map<string, Listed>();
      let cursor: string | undefined;
      let maxUpdatedAt: number | undefined;
      do {
        const response = await this.request<ThreadListResponse>(
          "thread/list",
          { ...threadListBaseParams, ...(cursor ? { cursor } : {}) } satisfies ThreadListParams,
          { signal: controller.signal },
        );
        if (controller.signal.aborted) return;
        cursor = response.nextCursor ?? undefined;
        const previousSize = all.size;
        for (const thread of response.data ?? []) {
          if (typeof thread.updatedAt === "number" && Number.isFinite(thread.updatedAt)) {
            maxUpdatedAt =
              maxUpdatedAt === undefined
                ? thread.updatedAt
                : Math.max(maxUpdatedAt, thread.updatedAt);
          }
          if (standaloneThread(thread) && !all.has(thread.id)) {
            this.#liveStarts.delete(thread.id);
            all.set(thread.id, threadToListed(thread, response));
          }
        }
        if (cursor && all.size === previousSize) continue;

        // Keep live starts not yet in the snapshot and retain the old tail until the final page.
        const next: Listed[] = [];
        const stale: Listed[] = [];
        for (const listed of this.sessions ?? []) {
          const incoming = all.get(listed.id);
          if (incoming) {
            this.#reconcileSnapshot(listed, incoming, changes.get(listed.id));
            continue;
          }
          const change = changes.get(listed.id);
          if (change !== null && ((change && "id" in change) || this.#liveStarts.has(listed.id)))
            next.push(listed);
          else if (cursor) stale.push(listed);
        }
        for (const [id, listed] of all) {
          const change = changes.get(id);
          if (change !== null) next.push(change ? mergeListing(listed, change) : listed);
        }
        if (!cursor || next.length || stale.length) {
          this.sessions = stale.length ? next.concat(stale) : next;
        }
      } while (cursor);
      this.#hasFullList = true;
      this.#lastSyncedAt = Date.now();
      this.listError = false;
      if (maxUpdatedAt !== undefined) {
        this.#lastUpdatedAt =
          this.#lastUpdatedAt === undefined
            ? maxUpdatedAt
            : Math.max(this.#lastUpdatedAt, maxUpdatedAt);
      }
    } catch {
      if (!controller.signal.aborted && !silent) this.listError = true;
    } finally {
      this.#finishRefresh(controller);
    }
  }

  #finishRefresh(controller: AbortController): void {
    if (this.#threadRefresh?.controller !== controller) return;
    this.#threadRefresh = undefined;
    this.refreshing = false;
  }

  #recordUpdatedAt(thread: Pick<Thread, "updatedAt">): void {
    if (typeof thread.updatedAt === "number" && Number.isFinite(thread.updatedAt)) {
      this.#lastUpdatedAt =
        this.#lastUpdatedAt === undefined
          ? thread.updatedAt
          : Math.max(this.#lastUpdatedAt, thread.updatedAt);
    }
  }

  syncThreads(minIntervalMs = 0): Promise<void> {
    if (this.connection !== "open" || this.#threadRefresh) return Promise.resolve();
    if (minIntervalMs > 0 && Date.now() - this.#lastSyncedAt < minIntervalMs) {
      return Promise.resolve();
    }
    if (
      this.listError ||
      !this.#hasFullList ||
      this.#lastUpdatedAt === undefined ||
      !this.sessions?.length
    ) {
      return this.refreshThreads(true);
    }
    return this.#syncThreadsIncremental(true);
  }

  #syncThreadsOnOpen(): Promise<void> {
    if (
      this.listError ||
      !this.#hasFullList ||
      this.#lastUpdatedAt === undefined ||
      !this.sessions?.length
    ) {
      return this.refreshThreads();
    }
    return this.#syncThreadsIncremental();
  }

  async #syncThreadsIncremental(silent = false): Promise<void> {
    this.#threadRefresh?.controller.abort();
    const controller = new AbortController();
    const changes = new Map<string, ListingChange>();
    this.#threadRefresh = { controller, changes };
    if (!silent) this.refreshing = true;
    const watermark = this.#lastUpdatedAt!;
    const checkIds = (this.sessions ?? [])
      .filter(
        (session) => session.status.running || session.waiting || this.#liveStarts.has(session.id),
      )
      .map((session) => session.id);
    try {
      const seen = new Set<string>();
      const upserts = new Map<string, Listed>();
      const removed = new Set<string>();
      let nextUpdatedAt = watermark;
      const trackUpdatedAt = (thread: Pick<Thread, "updatedAt">) => {
        if (typeof thread.updatedAt === "number" && Number.isFinite(thread.updatedAt)) {
          nextUpdatedAt = Math.max(nextUpdatedAt, thread.updatedAt);
        }
      };

      let cursor: string | undefined;
      do {
        const response: ThreadListResponse = await this.request<ThreadListResponse>(
          "thread/list",
          {
            ...threadListBaseParams,
            sortKey: "updated_at",
            updatedAfter: watermark,
            ...(cursor ? { cursor } : {}),
          } satisfies ThreadListParams,
          { signal: controller.signal },
        );
        if (controller.signal.aborted) return;
        cursor = response.nextCursor ?? undefined;
        const page = response.data ?? [];
        let reachedWatermark = false;
        for (const thread of page) {
          trackUpdatedAt(thread);
          if (standaloneThread(thread)) {
            seen.add(thread.id);
            if (!upserts.has(thread.id)) upserts.set(thread.id, threadToListed(thread, response));
          }
          if (typeof thread.updatedAt === "number" && thread.updatedAt < watermark) {
            reachedWatermark = true;
          }
        }
        if (!page.length || reachedWatermark) break;
      } while (cursor);

      cursor = undefined;
      do {
        const response: ThreadListResponse = await this.request<ThreadListResponse>(
          "thread/list",
          {
            ...threadListBaseParams,
            archived: true,
            sortKey: "updated_at",
            updatedAfter: watermark,
            ...(cursor ? { cursor } : {}),
          } satisfies ThreadListParams,
          { signal: controller.signal },
        );
        if (controller.signal.aborted) return;
        cursor = response.nextCursor ?? undefined;
        const page = response.data ?? [];
        let reachedWatermark = false;
        for (const thread of page) {
          seen.add(thread.id);
          if (!upserts.has(thread.id)) removed.add(thread.id);
          if (typeof thread.updatedAt === "number" && thread.updatedAt < watermark) {
            reachedWatermark = true;
          }
        }
        if (!page.length || reachedWatermark) break;
      } while (cursor);

      const uncheckedActive = checkIds.filter((id) => !seen.has(id));
      for (let i = 0; i < uncheckedActive.length; i += 100) {
        const batch = uncheckedActive.slice(i, i + 100);
        const response = await this.request<ThreadListResponse>(
          "thread/list",
          {
            ...threadListBaseParams,
            includedThreadIds: batch,
            limit: batch.length,
          } satisfies ThreadListParams,
          { signal: controller.signal },
        );
        if (controller.signal.aborted) return;
        const found = new Set<string>();
        for (const thread of response.data ?? []) {
          trackUpdatedAt(thread);
          if (standaloneThread(thread)) {
            found.add(thread.id);
            upserts.set(thread.id, threadToListed(thread, response));
          }
        }
        for (const id of batch) {
          if (!found.has(id) && !this.#liveStarts.has(id)) removed.add(id);
        }
      }

      if (controller.signal.aborted) return;
      const existingIds = new Set<string>();
      let next: Listed[] = [];
      for (const session of this.sessions ?? []) {
        const change = changes.get(session.id);
        if (change === null) continue;
        if (removed.has(session.id) && change === undefined) {
          this.#liveStarts.delete(session.id);
          continue;
        }
        existingIds.add(session.id);
        const incoming = upserts.get(session.id);
        if (incoming) this.#reconcileSnapshot(session, incoming, change);
        const updated = incoming ?? session;
        next.push(change ? mergeListing(updated, change) : updated);
      }
      for (const [id, listed] of upserts) {
        this.#liveStarts.delete(id);
        if (existingIds.has(id)) continue;
        const change = changes.get(id);
        if (change === null) continue;
        const entry = change ? mergeListing(listed, change) : listed;
        next = insertListingInOrder(next, entry);
      }
      this.sessions = next;
      this.#lastSyncedAt = Date.now();
      this.#lastUpdatedAt =
        this.#lastUpdatedAt === undefined
          ? nextUpdatedAt
          : Math.max(this.#lastUpdatedAt, nextUpdatedAt);
    } catch {
      if (!controller.signal.aborted && !silent) this.listError = true;
    } finally {
      this.#finishRefresh(controller);
    }
  }

  async #reconcileUnarchived(threadId: string): Promise<void> {
    this.#unarchiveReads.get(threadId)?.abort();
    const controller = new AbortController();
    this.#unarchiveReads.set(threadId, controller);
    try {
      const response = await this.request<ThreadListResponse>(
        "thread/list",
        {
          ...threadListBaseParams,
          includedThreadIds: [threadId],
          limit: 1,
        } satisfies ThreadListParams,
        { signal: controller.signal },
      );
      if (controller.signal.aborted) return;
      const thread = (response.data ?? []).find(
        (entry) => entry.id === threadId && standaloneThread(entry),
      );
      if (!thread) return;
      this.#liveStarts.delete(thread.id);
      this.#recordUpdatedAt(thread);
      this.#changeListing(thread.id, threadToListed(thread, response), "unarchive");
    } catch {
      if (!controller.signal.aborted) this.listError = true;
    } finally {
      if (this.#unarchiveReads.get(threadId) === controller) this.#unarchiveReads.delete(threadId);
    }
  }

  start(): void {
    this.#threadRefresh?.controller.abort();
    this.#stop?.();
    this.#stopNotifications?.();
    this.#stopNotifications = this.onNotification((notification) => {
      this.#handleNotification(notification);
    });
    this.#stop = this.#connector.connect(
      (connection, error) => {
        if (connection === "connecting" && this.connection === "lost") return;
        this.connection = connection;
        this.error = error?.message;
        if (connection !== "open") {
          this.#geminiRead?.abort();
          this.#questions = new Set();
          this.wakeups = {};
          this.#stopRateLimitsPolling();
        }
      },
      (info) => {
        this.info = info;
        this.cachedProfiles = undefined;
        this.cachedModels.clear();
        this.#rateLimitsUnsupported = false;
        this.#rateLimitsPushed = false;
        void this.#syncThreadsOnOpen();
        // Older connectors and machines without --gemini-web don't expose this resource.
        void this.syncGemini().catch(() => {
          this.gemini = undefined;
        });
        void this.#refreshRateLimits(true);
        this.#startRateLimitsPolling();
        for (const listener of this.#openListeners) listener(info);
      },
    );
  }

  retry(): void {
    if (
      this.connection !== "lost" &&
      this.connection !== "disconnected" &&
      this.connection !== "incompatible"
    )
      return;
    this.connection = "connecting";
    this.start();
  }

  #reconcileSnapshot(previous: Listed, incoming: Listed, change: ListingChange | undefined): void {
    if (previous.updated && previous.updated > (incoming.updated ?? 0))
      incoming.updated = previous.updated;
    // The first snapshot is a baseline, not a backlog of unread messages.
    // Compare revisions, not turn IDs: the earliest unread turn can stay
    // fixed across multiple completions. A live receipt beats a stale page.
    if (change === null || change?.nativeReceipt) return;
    const receipt = incoming.nativeReceipt;
    if (
      previous.nativeReceipt &&
      receipt?.firstUnread?.type === "turn" &&
      receipt.revision !== previous.nativeReceipt.revision
    ) {
      this.#syncListingReadState(
        incoming.id,
        incoming,
        this.#receiptPosition(previous, receipt.firstUnread.turnId),
      );
    }
  }

  #changeListing(
    threadId: string,
    change: ListingChange,
    source?: "turn" | "unarchive",
  ): Listed | undefined {
    const pending = this.#liveStarts.get(threadId);
    if (pending && change && !("id" in change)) {
      const next = mergeListing(pending, change);
      if (next.status.running || source === "turn") {
        this.#liveStarts.set(threadId, null);
        change = next;
      } else {
        this.#liveStarts.set(threadId, next);
      }
    }
    const changes = this.#threadRefresh?.changes;
    if (changes) {
      const previous = changes.get(threadId);
      if (!change || "id" in change) changes.set(threadId, change);
      else if (previous !== null) changes.set(threadId, { ...previous, ...change });
    }

    const current = this.sessions ?? [];
    const index = current.findIndex((s) => s.id === threadId);
    if (index < 0) {
      if (change && "id" in change) {
        this.sessions =
          source === "unarchive" ? insertListingInOrder(current, change) : [change, ...current];
        return change;
      }
      return undefined;
    }
    const next = current.slice();
    if (!change) {
      next.splice(index, 1);
      this.sessions = next;
      return undefined;
    }
    const previous = current[index];
    const merged = mergeListing(previous, change);
    next[index] = merged;
    this.sessions = next;
    return merged;
  }

  #receiptPosition(previous: Listed | undefined, turnId: string): UnreadPosition {
    // Native clients can leave a much older turn unread even after a WebUI read.
    const prior = previous?.nativeReceipt?.firstUnread;
    return prior?.type === "turn" && prior.turnId === turnId
      ? { after: previous?.updated }
      : { turnId };
  }

  #syncListingReadState(
    threadId: string,
    updated: Listed | undefined,
    position: UnreadPosition,
  ): void {
    if (hub.isActivelyFocused(this.id, threadId))
      void hub.markRead(this.id, threadId, updated, true);
    else void hub.markUnread(this.id, threadId, position);
  }

  removeListing(threadId: string): void {
    this.#unarchiveReads.get(threadId)?.abort();
    this.#liveStarts.delete(threadId);
    this.#changeListing(threadId, null);
    void hub.forgetThreadState(this.id, threadId);
  }

  #handleNotification(notification: ServerNotification): void {
    switch (notification.method) {
      case "thread/started": {
        const { thread } = notification.params;
        if (!standaloneThread(thread)) break;
        const listed = threadToListed(thread);
        this.#unarchiveReads.get(listed.id)?.abort();
        if (!this.sessions?.some((s) => s.id === listed.id)) {
          if (!thread.preview?.trim() && !thread.forkedFromId && !listed.status.running) {
            this.#liveStarts.set(listed.id, listed);
            break;
          }
          this.#liveStarts.set(listed.id, null);
        }
        this.#changeListing(listed.id, listed);
        break;
      }
      case "thread/readState/changed": {
        // Unlike transcript events, terminal receipts reach detached clients.
        // Only WebUI interaction acknowledges the WebUI's unread marker.
        const { threadId, readState } = notification.params;
        if (readState.firstUnread?.type !== "turn") {
          this.#changeListing(threadId, { nativeReceipt: readState });
          break;
        }
        const position = this.#receiptPosition(
          this.sessions?.find((s) => s.id === threadId),
          readState.firstUnread.turnId,
        );
        const updated = this.#changeListing(
          threadId,
          {
            nativeReceipt: readState,
            updated: Date.now(),
          },
          "turn",
        );
        // A durable receipt can beat the first page containing its row.
        this.#syncListingReadState(threadId, updated, position);
        break;
      }
      case "item/completed": {
        const { threadId, item } = notification.params;
        if (item.type !== "agentMessage") break;
        const updated = this.#changeListing(threadId, { updated: Date.now() }, "turn");
        if (updated)
          this.#syncListingReadState(threadId, updated, {
            turnId: notification.params.turnId,
            itemId: item.id,
          });
        break;
      }
      case "turn/started":
      case "turn/completed": {
        const { threadId, turn } = notification.params;
        const at = notification.method === "turn/started" ? turn.startedAt : turn.completedAt;
        const updated = this.#changeListing(
          threadId,
          at && Number.isFinite(at) ? { updated: at * 1000 } : {},
          "turn",
        );
        if (notification.method === "turn/completed" && updated?.modelProvider === GEMINI_WEB)
          void this.refreshGemini();
        if (notification.method === "turn/completed" && updated) {
          const message = turn.items?.find((item) => item.type === "agentMessage");
          if (message)
            this.#syncListingReadState(threadId, updated, { turnId: turn.id, itemId: message.id });
        }
        break;
      }
      case "thread/closed": {
        const { threadId } = notification.params;
        if (this.#liveStarts.get(threadId)) this.#liveStarts.delete(threadId);
        break;
      }
      case "thread/pendingQuestions/changed":
        this.#questions = new Set(notification.params.threadIds);
        break;
      case "thread/wakeups/changed":
        this.wakeups = notification.params.nextAt;
        break;
      case "thread/status/changed": {
        const { threadId, status } = notification.params;
        if (status.type === "notLoaded" && this.#liveStarts.get(threadId))
          this.#liveStarts.delete(threadId);
        this.#changeListing(threadId, listedActivity(status));
        break;
      }
      case "thread/settings/updated": {
        const { threadId, threadSettings } = notification.params;
        if (threadSettings.cwd) this.#changeListing(threadId, { workspace: threadSettings.cwd });
        break;
      }
      case "thread/name/updated": {
        const { threadId, threadName, threadDescription } = notification.params;
        const change: Partial<Pick<Listed, "title" | "description">> = {};
        if (threadName) change.title = threadName;
        if (threadDescription) change.description = threadDescription;
        if (change.title || change.description) this.#changeListing(threadId, change);
        break;
      }
      case "thread/archived":
      case "thread/deleted": {
        this.removeListing(notification.params.threadId);
        break;
      }
      case "thread/unarchived": {
        void this.#reconcileUnarchived(notification.params.threadId);
        break;
      }
      case "account/rateLimits/updated": {
        const merged = mergeRateLimitSnapshot(this.rateLimits, notification.params.rateLimits);
        if (merged) {
          this.#rateLimitsPushed = true;
          this.#stopRateLimitsPolling();
          this.rateLimits = merged;
          this.rateLimitsUpdatedAt = Date.now();
          saveCachedCodexUsage(this.id, merged, this.rateLimitsUpdatedAt);
        }
        break;
      }
      default:
        break;
    }
  }

  // What the machine's connection means to someone choosing where to work.
  get state(): { text: string; tone: "open" | "warn" | "alert" | "" } {
    switch (this.connection) {
      case "open":
        return { text: "Connected", tone: "open" };
      case "reconnecting":
        return { text: "Reconnecting…", tone: "warn" };
      case "disconnected":
        return { text: "Disconnected", tone: "alert" };
      case "lost":
        return { text: "Offline · retrying", tone: "warn" };
      case "required":
        return { text: "Token rejected", tone: "alert" };
      case "incompatible":
        return { text: "Incompatible version", tone: "alert" };
      default:
        return { text: "Connecting…", tone: "" };
    }
  }

  #clearRateLimitsPollTimer(): void {
    if (this.#rateLimitsPollTimer !== undefined) {
      clearInterval(this.#rateLimitsPollTimer);
      this.#rateLimitsPollTimer = undefined;
    }
  }

  #startRateLimitsPolling(): void {
    this.#clearRateLimitsPollTimer();
    if (this.#rateLimitsUnsupported || this.#rateLimitsPushed) return;
    this.#rateLimitsPollTimer = setInterval(() => {
      if (this.connection !== "open" || this.#rateLimitsUnsupported || this.#rateLimitsPushed) {
        this.#stopRateLimitsPolling();
        return;
      }
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      void this.#refreshRateLimits(false);
    }, RATE_LIMIT_POLL_INTERVAL_MS);
  }

  #stopRateLimitsPolling(): void {
    this.#clearRateLimitsPollTimer();
    this.#rateLimitsController?.abort();
    this.#rateLimitsController = undefined;
    this.rateLimitsLoading = false;
  }

  async #refreshRateLimits(showLoading: boolean): Promise<void> {
    if (this.#rateLimitsUnsupported || this.connection !== "open") return;
    this.#rateLimitsController?.abort();
    const controller = new AbortController();
    this.#rateLimitsController = controller;
    if (showLoading && !this.rateLimits) this.rateLimitsLoading = true;
    try {
      const response = await this.request<GetAccountRateLimitsResponse>(
        "account/rateLimits/read",
        { excludeResetCreditDetails: true },
        { signal: controller.signal },
      );
      if (controller.signal.aborted) return;
      const snapshot = extractRateLimitSnapshot(response);
      if (snapshot) {
        const merged = mergeRateLimitSnapshot(this.rateLimits, snapshot) ?? snapshot;
        this.rateLimits = merged;
        this.rateLimitsUpdatedAt = Date.now();
        saveCachedCodexUsage(this.id, merged, this.rateLimitsUpdatedAt);
      }
    } catch (error) {
      if (controller.signal.aborted) return;
      if (isRateLimitsUnsupportedError(error)) {
        this.#rateLimitsUnsupported = true;
        this.#stopRateLimitsPolling();
      }
    } finally {
      if (this.#rateLimitsController === controller) {
        this.#rateLimitsController = undefined;
        this.rateLimitsLoading = false;
      }
    }
  }

  authorize(token: string): void {
    this.#connector.authorize(token);
    this.#threadRefresh?.controller.abort();
    this.#geminiRead?.abort();
    this.gemini = undefined;
    this.#stopRateLimitsPolling();
    for (const controller of this.#unarchiveReads.values()) controller.abort();
    this.#unarchiveReads.clear();
    this.#liveStarts.clear();
    this.#hasFullList = false;
    this.#lastUpdatedAt = undefined;
    this.#lastSyncedAt = 0;
    this.rateLimits = undefined;
    this.rateLimitsUpdatedAt = undefined;
    clearCachedCodexUsage(this.id);
    this.#rateLimitsUnsupported = false;
    this.#rateLimitsPushed = false;
    this.#token = token.trim();
    this.connection = "connecting";
    this.error = undefined;
  }

  close(): void {
    this.#threadRefresh?.controller.abort();
    this.#geminiRead?.abort();
    this.gemini = undefined;
    this.#stopRateLimitsPolling();
    for (const controller of this.#unarchiveReads.values()) controller.abort();
    this.#unarchiveReads.clear();
    this.#liveStarts.clear();
    this.#hasFullList = false;
    this.#lastUpdatedAt = undefined;
    this.#lastSyncedAt = 0;
    this.#stop?.();
    this.#stopNotifications?.();
    this.#openListeners.clear();
    this.#connector.close();
    this.#token = "";
  }
}

class Hub {
  machines = $state.raw<Machine[]>([]);
  threadStates = new SvelteMap<string, ThreadCardState>();
  loaded = $state(false);
  storageError = $state<string>();
  ready: Promise<void>;
  #lastMachine?: string;
  #restoreError?: string;
  #failedWrites = new Set<string>();
  #threadWriteQueues = new Map<string, { inFlight: Promise<void>; pending?: QueuedThreadWrite }>();
  #focusedThread?: { machineId: string; threadId: string; sessions?: Listed[] };
  threadStorageError = $state<string>();
  #threadChannel?: BroadcastChannel;
  #orderVersion = $state(0);

  constructor() {
    try {
      this.#lastMachine = localStorage.getItem(lastMachineKey) ?? undefined;
    } catch {
      // Keep the selection for this tab when browser storage is unavailable.
    }
    if (typeof window !== "undefined" && typeof BroadcastChannel !== "undefined") {
      this.#threadChannel = new BroadcastChannel("mekugi.thread-state");
      this.#threadChannel.addEventListener("message", ({ data }: MessageEvent<ThreadCardState>) => {
        const key = threadStateId(data.machineId, data.threadId);
        if (!this.#threadWriteQueues.has(key)) this.#setThreadState(data);
      });
    }
    this.ready = this.#load();
  }

  async #load(): Promise<void> {
    if (
      typeof fetch !== "function" ||
      typeof location !== "object" ||
      !/^https?:$/.test(location.protocol ?? "")
    ) {
      this.loaded = true;
      return;
    }
    const threadStates = this.#loadThreadStates();
    const restored: Machine[] = [];
    let restoreError: string | undefined;
    try {
      const response = await fetch(machinesEndpoint, { cache: "no-store" });
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      const payload = (await response.json()) as { machines?: unknown };
      if (!payload || !Array.isArray(payload.machines)) throw new Error("Invalid machines payload");
      const existing = new Set(this.machines.map((machine) => machine.id));
      for (const record of payload.machines) {
        try {
          if (
            !record ||
            typeof record !== "object" ||
            typeof (record as SavedMachine).id !== "string" ||
            !(record as SavedMachine).id.trim() ||
            typeof (record as SavedMachine).label !== "string" ||
            typeof (record as SavedMachine).endpoint !== "string" ||
            typeof (record as SavedMachine).token !== "string"
          )
            throw new Error("Invalid saved machine");
          const saved = record as SavedMachine;
          if (existing.has(saved.id)) continue;
          restored.push(new Machine(saved.label, saved.endpoint, saved.token, saved.id));
        } catch {
          restoreError =
            "Some saved machines could not be restored. Add them again under Machines.";
        }
      }
    } catch {
      restoreError = "Saved machines could not be read from the server.";
    }
    await threadStates;
    if (restored.length) {
      this.machines = [...restored, ...this.machines];
      for (const machine of restored) machine.start();
    }
    this.#restoreError = restoreError;
    if (!this.#failedWrites.size) this.storageError = restoreError;
    this.loaded = true;
  }

  async #loadThreadStates(): Promise<void> {
    if (
      typeof fetch !== "function" ||
      typeof location !== "object" ||
      !/^https?:$/.test(location.protocol ?? "")
    )
      return;
    try {
      const response = await fetch(threadStatesEndpoint, {
        cache: "no-store",
        signal: AbortSignal.timeout(10000),
      });
      if (!response.ok) throw new Error();
      const payload = (await response.json()) as { states?: unknown };
      if (!Array.isArray(payload?.states)) throw new Error();
      for (const item of payload.states) {
        if (
          !item ||
          typeof item !== "object" ||
          typeof (item as ThreadCardState).machineId !== "string" ||
          typeof (item as ThreadCardState).threadId !== "string"
        )
          continue;
        const state = item as ThreadCardState;
        const key = threadStateId(state.machineId, state.threadId);
        if (!this.threadStates.has(key) && !this.#threadWriteQueues.has(key)) {
          this.#setThreadState(state);
        }
      }
    } catch {
      this.threadStorageError =
        "Saved pins and read status could not be loaded. Reload to try again.";
    }
  }

  #enqueueThreadWrite(machineId: string, threadId: string, op: QueuedThreadWrite): Promise<void> {
    const key = threadStateId(machineId, threadId);
    const existing = this.#threadWriteQueues.get(key);
    if (existing) {
      if (op.delete) {
        existing.pending = { delete: true };
      } else if (existing.pending && !existing.pending.delete) {
        const pending = existing.pending.patch;
        // Keep a queued acknowledgement before a subsequent background update.
        existing.pending = { delete: false, patch: { ...pending, ...op.patch } };
        if (existing.pending.patch.readAt !== undefined)
          delete existing.pending.patch.expectedReadAt;
      } else {
        existing.pending = { delete: false, patch: { ...op.patch } };
      }
      return existing.inFlight;
    }
    const entry: { inFlight: Promise<void>; pending?: QueuedThreadWrite } = {
      inFlight: Promise.resolve(),
      pending: op.delete ? { delete: true } : { delete: false, patch: { ...op.patch } },
    };
    const drain = (async () => {
      try {
        while (entry.pending) {
          const next = entry.pending;
          entry.pending = undefined;
          const saved = await this.#sendThreadWrite(machineId, threadId, next);
          if (saved) {
            if (!entry.pending) this.#setThreadState(saved);
            this.#threadChannel?.postMessage(saved);
          } else if (!next.delete) {
            const { archived, pinned } = next.patch;
            if (archived !== undefined && this.isArchived(machineId, threadId) === archived)
              this.#setThreadState({
                machineId,
                threadId,
                ...this.threadState(machineId, threadId),
                archived: !archived,
              });
            if (pinned === undefined) continue;
            const state = this.threadState(machineId, threadId);
            if (!!state?.pinned === next.patch.pinned)
              this.#setThreadState({ machineId, threadId, ...state, pinned: !next.patch.pinned });
          }
        }
      } finally {
        this.#threadWriteQueues.delete(key);
      }
    })();
    entry.inFlight = drain;
    this.#threadWriteQueues.set(key, entry);
    return drain;
  }

  async #sendThreadWrite(
    machineId: string,
    threadId: string,
    op: QueuedThreadWrite,
  ): Promise<ThreadCardState | undefined> {
    if (
      typeof fetch !== "function" ||
      typeof location !== "object" ||
      !/^https?:$/.test(location.protocol ?? "")
    )
      return;
    const url =
      threadStatesEndpoint +
      "/" +
      encodeURIComponent(machineId) +
      "/" +
      encodeURIComponent(threadId);
    try {
      const signal = AbortSignal.timeout(10000);
      const response = await fetch(
        url,
        op.delete
          ? { method: "DELETE", signal }
          : {
              signal,
              method: "PUT",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ machineId, threadId, ...op.patch }),
            },
      );
      if (!response.ok) throw new Error();
      if (op.delete) return { machineId, threadId };
      if (response.status === 204) return this.threadState(machineId, threadId);
      return (await response.json()) as ThreadCardState;
    } catch {
      this.threadStorageError =
        "Some thread changes could not be saved. Reload to check saved state.";
    }
  }

  #setThreadState(state: ThreadCardState): void {
    const key = threadStateId(state.machineId, state.threadId);
    const prev = this.threadStates.get(key);
    if (
      !!state.pinned !== !!prev?.pinned ||
      !!state.unpinned !== !!prev?.unpinned ||
      !!state.unread !== !!prev?.unread
    )
      this.#orderVersion += 1;
    if (
      !state.pinned &&
      !state.unpinned &&
      !state.archived &&
      !state.alias &&
      !state.readAt &&
      !state.stateKey &&
      !state.unread
    )
      this.threadStates.delete(key);
    else this.threadStates.set(key, state);
  }

  threadState(machineId: string, threadId: string): ThreadCardState | undefined {
    return this.threadStates.get(threadStateId(machineId, threadId));
  }

  isPinned(machineId: string, threadId: string, remotePinned = false): boolean {
    const state = this.threadState(machineId, threadId);
    if (state?.pinned) return true;
    if (state?.unpinned) return false;
    return !!remotePinned;
  }

  isArchived(machineId: string, threadId: string): boolean {
    return !!this.threadState(machineId, threadId)?.archived;
  }

  async renameAcpThread(
    machineId: string,
    threadId: string,
    alias: string,
  ): Promise<string | undefined> {
    await this.#enqueueThreadWrite(machineId, threadId, { delete: false, patch: { alias } });
    if (this.threadState(machineId, threadId)?.alias !== alias)
      return "The thread name could not be saved.";
  }

  async archiveAcpThread(machineId: string, threadId: string): Promise<string | undefined> {
    const current = this.threadState(machineId, threadId);
    if (current?.archived) return;
    this.#setThreadState({ machineId, threadId, ...current, archived: true });
    await this.#enqueueThreadWrite(machineId, threadId, {
      delete: false,
      patch: { archived: true },
    });
    if (!this.isArchived(machineId, threadId)) return "The thread could not be archived.";
  }

  isUnread(machineId: string, thread: Listed): boolean {
    return isThreadUnread(thread, this.threadState(machineId, thread.id));
  }

  isActivelyFocused(machineId: string, threadId: string): boolean {
    const activeThreadId =
      view.acpAgent && view.acpSession ? `acp:${view.acpAgent}:${view.acpSession}` : view.session;
    return (
      isDocumentFocused() &&
      view.machine === machineId &&
      activeThreadId === threadId &&
      this.#focusedThread?.machineId === machineId &&
      this.#focusedThread?.threadId === threadId
    );
  }

  unreadJump = $state.raw<{ machineId: string; threadId: string; position: UnreadPosition }>();

  openThread(machineId: string, thread: Listed): void {
    // Capture before focus acknowledges the card, even on a same-thread click.
    const state = this.threadState(machineId, thread.id);
    this.unreadJump = undefined;
    if (state?.unread) {
      // Cards saved before message anchors may still have a native receipt.
      const receipt = thread.nativeReceipt?.firstUnread;
      const position =
        state.firstUnread ??
        (receipt?.type === "turn" ? { turnId: receipt.turnId } : { after: state.readUpdatedAt });
      this.unreadJump = { machineId, threadId: thread.id, position };
    }
    this.focusThread(machineId, thread.id, thread);
  }

  focusThread(machineId: string, threadId: string, listing?: Listed): void {
    if (typeof document !== "undefined" && document.hidden) return;
    const sessions = this.machines.find((m) => m.id === machineId)?.sessions;
    const thread = listing ?? sessions?.find((s) => s.id === threadId);
    const unread = thread
      ? this.isUnread(machineId, thread)
      : !!this.threadState(machineId, threadId)?.unread;
    if (
      !listing &&
      this.isActivelyFocused(machineId, threadId) &&
      this.#focusedThread?.sessions === sessions &&
      !unread
    )
      return;
    this.#focusedThread = { machineId, threadId, sessions };
    void this.markRead(machineId, threadId, thread);
  }

  clearThreadFocus(machineId?: string, threadId?: string): void {
    if (
      !machineId ||
      (this.#focusedThread?.machineId === machineId && this.#focusedThread.threadId === threadId)
    )
      this.#focusedThread = undefined;
  }

  async togglePin(machineId: string, threadId: string, remotePinned = false): Promise<void> {
    const current = this.threadState(machineId, threadId);
    const nextPinned = !this.isPinned(machineId, threadId, remotePinned);
    if (remotePinned) {
      const unpinned = !nextPinned;
      const next: ThreadCardState = {
        machineId,
        threadId,
        ...current,
        pinned: false,
        unpinned,
      };
      this.#setThreadState(next);
      await this.#enqueueThreadWrite(machineId, threadId, {
        delete: false,
        patch: { pinned: false, unpinned },
      });
      return;
    }
    const patch: ThreadStatePatch = current?.unpinned
      ? { pinned: nextPinned, unpinned: false }
      : { pinned: nextPinned };
    const next: ThreadCardState = {
      machineId,
      threadId,
      ...current,
      pinned: nextPinned,
      unpinned: false,
    };
    this.#setThreadState(next);
    await this.#enqueueThreadWrite(machineId, threadId, { delete: false, patch });
  }

  async markRead(
    machineId: string,
    threadId: string,
    thread?: Listed,
    activity = false,
  ): Promise<void> {
    const current = this.threadState(machineId, threadId);
    const threadUpdated = thread?.updated ?? thread?.started ?? 0;
    const nextStateKey = thread ? threadStateKey(thread) : current?.stateKey;
    const readAt = Math.max(Date.now(), threadUpdated, (current?.readAt ?? 0) + 1);
    if (
      !activity &&
      current?.readAt &&
      !current.unread &&
      (thread
        ? (current.readUpdatedAt ?? current.readAt) >= threadUpdated
        : current.readUpdatedAt === undefined)
    ) {
      return;
    }
    const patch: ThreadStatePatch = {
      readAt,
      ...(thread ? { readUpdatedAt: threadUpdated } : {}),
      ...(nextStateKey ? { stateKey: nextStateKey } : {}),
      unread: false,
      firstUnread: undefined,
    };
    const next: ThreadCardState = {
      machineId,
      threadId,
      ...current,
      ...patch,
    };
    if (!thread) delete next.readUpdatedAt;
    this.#setThreadState(next);
    await this.#enqueueThreadWrite(machineId, threadId, { delete: false, patch });
  }

  async markUnread(
    machineId: string,
    threadId: string,
    firstUnread: UnreadPosition,
  ): Promise<void> {
    const current = this.threadState(machineId, threadId);
    if (current?.unread) return;
    const next: ThreadCardState = {
      machineId,
      threadId,
      ...current,
      unread: true,
      firstUnread,
    };
    this.#setThreadState(next);
    await this.#enqueueThreadWrite(machineId, threadId, {
      delete: false,
      patch: { unread: true, firstUnread, expectedReadAt: current?.readAt ?? 0 },
    });
  }

  async forgetThreadState(machineId: string, threadId: string): Promise<void> {
    this.#setThreadState({ machineId, threadId });
    this.clearThreadFocus(machineId, threadId);
    await this.#enqueueThreadWrite(machineId, threadId, { delete: true });
  }

  async #removeThread(
    owner: Machine,
    threadId: string,
    method: "thread/archive" | "thread/delete",
  ): Promise<string | undefined> {
    try {
      await owner.request(method, { threadId });
      owner.removeListing(threadId);
      if (method === "thread/delete" && view.machine === owner.id && view.session === threadId) {
        compose(owner.id, this.allMachines || undefined, undefined, false);
      }
      return undefined;
    } catch (error) {
      return errorText(error);
    }
  }

  async archiveThread(owner: Machine, threadId: string): Promise<string | undefined> {
    return this.#removeThread(owner, threadId, "thread/archive");
  }

  async deleteThread(owner: Machine, threadId: string): Promise<string | undefined> {
    return this.#removeThread(owner, threadId, "thread/delete");
  }

  async #save(id: string, machine?: Machine): Promise<void> {
    if (
      typeof fetch !== "function" ||
      typeof location !== "object" ||
      !/^https?:$/.test(location.protocol ?? "")
    )
      return;
    const url = `${machinesEndpoint}/${encodeURIComponent(id)}`;
    try {
      const response = machine
        ? await fetch(url, {
            method: "PUT",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify(machine.saved()),
          })
        : await fetch(url, { method: "DELETE" });
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      this.#failedWrites.delete(id);
    } catch {
      this.#failedWrites.add(id);
    }
    this.storageError = this.#failedWrites.size
      ? "Machine changes could not be saved to the server. Reloading may restore older machines or tokens."
      : this.#restoreError;
  }

  ambiguous(machine: Machine): boolean {
    return this.machines.some((other) => other !== machine && other.label === machine.label);
  }

  get selected(): Machine | undefined {
    return this.machines.find((machine) => machine.id === view.machine);
  }

  rememberMachine(id: string): void {
    if (id === this.#lastMachine) return;
    this.#lastMachine = id;
    try {
      localStorage.setItem(lastMachineKey, id);
    } catch {
      // Keep the selection for this tab when storage is unavailable.
    }
  }

  composeFromFleet(): void {
    const target =
      this.selected ??
      this.machines.find((m) => m.id === this.#lastMachine) ??
      this.machines.find((m) => m.connection === "open") ??
      this.machines[0];
    if (!target) return;
    const workspace = view.workspace;
    compose(target.id, true);
    if (workspace && target.sessions?.some((s) => s.workspace === workspace))
      view.workspace = workspace;
  }

  get allMachines(): boolean {
    return this.machines.length > 1 && (!view.machine || (!!view.allMachines && !!this.selected));
  }

  get connectedCount(): number {
    return this.machines.filter((machine) => machine.connection === "open").length;
  }

  async syncThreads(minIntervalMs = 0): Promise<void> {
    await Promise.all(this.machines.map((machine) => machine.syncThreads(minIntervalMs)));
  }

  threads = $derived(
    this.orderThreads(
      (this.allMachines
        ? this.machines.flatMap((owner) => owner.rows)
        : (this.selected?.rows ?? [])
      ).filter((row) => !undo.isHidden(threadUndoKey(row.owner.id, row.thread.id))),
    ),
  );

  orderThreads<
    T extends { owner: Machine; thread: Listed; acp?: { pinned?: boolean; wakeAt?: number } },
  >(rows: T[]): T[] {
    void this.#orderVersion;
    const ranked = rows.map((row) => {
      const { owner, thread, acp } = row;
      const { status } = thread;
      // Active flags can include a request and work at the same time.
      // Use one activity score, then add the independent card signals.
      const needs = !acp && (thread.waiting || status.alert) ? owner.needs(thread) : [];
      let score = 0;
      const permission =
        acp && thread.waiting && !status.activeFlags?.includes("waitingOnUserInput");
      if (permission || needs.some((need) => need.kind === "approval")) score = 200;
      else if (thread.waiting || needs.length) score = 120;
      else if (status.activeFlags?.includes("waitingOnReminder")) score = 0;
      else if (status.activeFlags?.includes("waitingOnRetry")) score = 35;
      else if (status.activeFlags?.includes("waitingOnCommand")) score = 40;
      else if (status.running) score = 50;

      if (this.isUnread(owner.id, thread)) score += 30;
      if ((acp ? acp.wakeAt : owner.wakeups[thread.id]) != null) score += 20;
      if (this.isPinned(owner.id, thread.id, acp?.pinned)) score += 15;
      return { row, score, updated: thread.updated ?? thread.started ?? 0 };
    });
    ranked.sort((a, b) => b.score - a.score || b.updated - a.updated);
    return ranked.map(({ row }) => row);
  }

  threadLink({ thread, owner }: { thread: Listed; owner: Machine }) {
    return selectionHash({ machine: owner.id, session: thread.id, allMachines: this.allMachines });
  }

  async add(label: string, endpoint: string, token: string): Promise<string | undefined> {
    try {
      const machine = new Machine(label, endpoint, token);
      this.machines = [...this.machines, machine];
      machine.start();
      if (this.machines.length === 1) compose(machine.id);
      else if (!view.session) select(machine.id);
      await this.#save(machine.id, machine);
      return undefined;
    } catch (error) {
      return error instanceof Error ? error.message : "Could not add this machine.";
    }
  }

  async remove(id: string): Promise<void> {
    this.machines.find((machine) => machine.id === id)?.close();
    clearCachedMachineUsage(id);
    this.machines = this.machines.filter((machine) => machine.id !== id);
    for (const [key, state] of this.threadStates) {
      if (state.machineId === id) {
        this.threadStates.delete(key);
      }
    }
    if (this.#focusedThread?.machineId === id) this.#focusedThread = undefined;
    if (view.machine === id) select(undefined);
    await this.#save(id);
  }

  async authorize(id: string, token: string): Promise<string | undefined> {
    const machine = this.machines.find((candidate) => candidate.id === id);
    if (!machine) return "This machine connection was removed.";
    try {
      machine.authorize(token);
      await this.#save(id, machine);
      return undefined;
    } catch (error) {
      return error instanceof Error
        ? error.message
        : "Could not replace this machine's credential.";
    }
  }

  selectProfile(profiles: ProfileSummary[], preferred: string | undefined): string {
    const selected =
      profiles.find((item) => (item.id ?? "") === preferred) ??
      profiles.find((item) => item.isDefault);
    return selected?.id ?? "";
  }

  async startProfiles(
    machine: Machine,
    preferred: string | undefined,
    signal: AbortSignal,
  ): Promise<{ profiles: ProfileSummary[]; profile: string } | { error: string }> {
    try {
      const { data: profiles } = await machine.request<ProfileListResponse>(
        "profile/list",
        {},
        { signal },
      );
      machine.cachedProfiles = profiles;
      return { profiles, profile: this.selectProfile(profiles, preferred) };
    } catch (error) {
      // Servers predating profile/list only have the default catalog.
      const rpc = error instanceof TransportError ? error.rpcError : undefined;
      if (
        rpc?.code === -32601 ||
        (rpc?.code === -32000 && rpc.data?.status === 403 && rpc.data.outcome === "not_admitted")
      ) {
        machine.cachedProfiles = [];
        return { profiles: [], profile: "" };
      }
      return { error: errorText(error) };
    }
  }

  async startModels(
    machine: Machine,
    profile: string,
    signal: AbortSignal,
  ): Promise<{ models: Model[]; defaultModel: string } | { error: string }> {
    try {
      const response = await machine.request<ModelListResponse>(
        "model/list",
        {
          includeHidden: false,
          ...(profile ? { profile } : {}),
        },
        { signal },
      );
      const models = response.data ?? [];
      const visible = models.filter((m) => !m.hidden);
      const list = visible.length ? visible : models;
      const defaultEntry = list.find((m) => m.isDefault);
      const entry = {
        models: list,
        defaultModel: defaultEntry ? defaultEntry.id || defaultEntry.model : "",
      };
      machine.cachedModels.set(profile, entry);
      return entry;
    } catch (error) {
      return { error: errorText(error) };
    }
  }

  async createSession(
    start: Start,
    machine: Machine,
    signal?: AbortSignal,
  ): Promise<{ response: ThreadStartResponse } | { error: string }> {
    try {
      const config = start.gemini
        ? {
            gemini_web: {
              account_id: start.gemini.accountId,
              workspace_context: start.gemini.workspaceContext,
              ...(start.gemini.mode ? { mode: start.gemini.mode } : {}),
            },
            ...(start.gemini.mode === "chat" && start.effort
              ? { model_reasoning_effort: start.effort }
              : {}),
          }
        : start.effort
          ? { model_reasoning_effort: start.effort }
          : null;
      const params: ThreadStartParams = {
        cwd: start.workspace || null,
        ...(start.gemini
          ? { modelProvider: GEMINI_WEB }
          : start.profile
            ? { profile: start.profile }
            : {}),
        model: start.model || null,
        ...(config ? { config } : {}),
      };
      const response = await machine.request<ThreadStartResponse>("thread/start", params, {
        signal,
      });
      if (start.gemini && response.modelProvider !== GEMINI_WEB) {
        return { error: "This machine did not start a Gemini thread. Nothing was sent." };
      }
      return { response };
    } catch (error) {
      return { error: errorText(error, true) };
    }
  }
}

export const hub = new Hub();
