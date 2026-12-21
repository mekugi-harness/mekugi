import { SvelteMap } from "svelte/reactivity";
import type {
  InitializeResponse,
  Listed,
  Model,
  ModelListResponse,
  RemoteHumanMethod,
  RequestId,
  ResourceRequest,
  ServerNotification,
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
  selectionHash,
  errorText,
  newIdentity,
  type Connection,
  type RequestOptions,
  type ResourceKind,
} from "./transport";
import type { InitialInput, PendingAttachment } from "./attachments";
import { compose, select, view } from "./view.svelte";

type SavedMachine = { id: string; label: string; endpoint: string; token: string };
export type ThreadCardState = {
  machineId: string;
  threadId: string;
  pinned?: boolean;
  readAt?: number;
  stateKey?: string;
  unread?: boolean;
};
type ThreadStatePatch = Partial<Pick<ThreadCardState, "pinned" | "readAt" | "stateKey" | "unread">>;
type QueuedThreadWrite = { delete: true } | { delete: false; patch: ThreadStatePatch };
type ListingChange =
  | Listed
  | Partial<Pick<Listed, "title" | "description" | "status" | "waiting" | "updated">>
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

export function isThreadUnread(thread: Listed, state?: ThreadCardState): boolean {
  if (!state) return false;
  if (state.unread) return true;
  const updated = thread.updated ?? thread.started ?? 0;
  if (state.readAt && updated > state.readAt) return true;
  if (state.stateKey && threadStateKey(thread) !== state.stateKey) return true;
  return false;
}

function isDocumentFocused(): boolean {
  if (typeof document === "undefined") return false;
  return !document.hidden && (typeof document.hasFocus !== "function" || document.hasFocus());
}
const threadListBaseParams: ThreadListParams = {
  limit: 100,
  archived: false,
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
      return {
        running: true,
        text: waitingApproval
          ? "Waiting for approval"
          : waitingInput
            ? "Waiting for input"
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

function provisionalTitle(preview: string | null | undefined): string | undefined {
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

function threadToListed(thread: Thread): Listed {
  return {
    id: thread.id,
    title: thread.name || provisionalTitle(thread.preview) || undefined,
    description: thread.description || undefined,
    workspace: thread.cwd || undefined,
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
  rows = $derived(
    (this.sessions ?? []).map((thread) => ({
      thread,
      owner: this,
      key: `${this.id.length}:${this.id}${thread.id}`,
    })),
  );
  refreshing = $state(false);
  listError = $state(false);
  // Unsent first messages, including machine paths, stay on their original target.
  draft = $state<{
    text: string;
    items: PendingAttachment[];
    skills?: InitialInput["skills"];
    workspace?: string;
    model?: string;
    effort?: string;
  }>({ text: "", items: [] });
  connection = $state<Connection>("connecting");
  error = $state<string | undefined>();
  info = $state.raw<InitializeResponse | undefined>();
  #connector: Connector;
  #token: string;
  #stop?: () => void;
  #stopNotifications?: () => void;
  #threadRefresh?: { controller: AbortController; changes: Map<string, ListingChange> };
  #unarchiveReads = new Map<string, AbortController>();
  #hasFullList = false;
  #lastUpdatedAt?: number;
  #openListeners = new Set<(info: InitializeResponse) => void>();

  constructor(label: string, endpoint: string, token: string, id = newIdentity()) {
    this.id = id;
    this.label = label.trim();
    if (!this.label) throw new Error("Enter a machine label.");
    this.#connector = new Connector(endpoint, token);
    this.endpoint = this.#connector.endpoint;
    this.#token = token.trim();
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

  respond(id: RequestId, result: unknown): void {
    this.#connector.respond(id, result);
  }

  respondError(id: RequestId, code: number, message: string): void {
    this.#connector.respondError(id, code, message);
  }

  async refreshThreads(): Promise<void> {
    this.#threadRefresh?.controller.abort();
    const controller = new AbortController();
    const changes = new Map<string, ListingChange>();
    this.#threadRefresh = { controller, changes };
    this.refreshing = true;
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
            all.set(thread.id, threadToListed(thread));
          }
        }
        if (cursor && all.size === previousSize) continue;

        // Keep live starts not yet in the snapshot and retain the old tail until the final page.
        const next: Listed[] = [];
        const stale: Listed[] = [];
        for (const listed of this.sessions ?? []) {
          const incoming = all.get(listed.id);
          if (incoming) {
            if (listed.updated && listed.updated > (incoming.updated ?? 0))
              incoming.updated = listed.updated;
            continue;
          }
          const change = changes.get(listed.id);
          if (change && "id" in change) next.push(listed);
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
      this.listError = false;
      if (maxUpdatedAt !== undefined) {
        this.#lastUpdatedAt =
          this.#lastUpdatedAt === undefined
            ? maxUpdatedAt
            : Math.max(this.#lastUpdatedAt, maxUpdatedAt);
      }
    } catch {
      if (!controller.signal.aborted) this.listError = true;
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

  async #syncThreadsIncremental(): Promise<void> {
    this.#threadRefresh?.controller.abort();
    const controller = new AbortController();
    const changes = new Map<string, ListingChange>();
    this.#threadRefresh = { controller, changes };
    this.refreshing = true;
    const watermark = this.#lastUpdatedAt!;
    const activeIds = (this.sessions ?? [])
      .filter((session) => session.status.running || session.waiting)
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
            if (!upserts.has(thread.id)) upserts.set(thread.id, threadToListed(thread));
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

      const uncheckedActive = activeIds.filter((id) => !seen.has(id));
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
            upserts.set(thread.id, threadToListed(thread));
          }
        }
        for (const id of batch) {
          if (!found.has(id)) removed.add(id);
        }
      }

      if (controller.signal.aborted) return;
      const existingIds = new Set<string>();
      let next: Listed[] = [];
      for (const session of this.sessions ?? []) {
        const change = changes.get(session.id);
        if (change === null) continue;
        if (removed.has(session.id) && change === undefined) continue;
        existingIds.add(session.id);
        const incoming = upserts.get(session.id);
        if (incoming && session.updated && session.updated > (incoming.updated ?? 0))
          incoming.updated = session.updated;
        const updated = incoming ?? session;
        next.push(change ? mergeListing(updated, change) : updated);
      }
      for (const [id, listed] of upserts) {
        if (existingIds.has(id)) continue;
        const change = changes.get(id);
        if (change === null) continue;
        const entry = change ? mergeListing(listed, change) : listed;
        next = insertListingInOrder(next, entry);
      }
      this.sessions = next;
      this.#lastUpdatedAt =
        this.#lastUpdatedAt === undefined
          ? nextUpdatedAt
          : Math.max(this.#lastUpdatedAt, nextUpdatedAt);
    } catch {
      if (!controller.signal.aborted) this.listError = true;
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
      this.#recordUpdatedAt(thread);
      this.#changeListing(thread.id, threadToListed(thread), true);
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
      },
      (info) => {
        this.info = info;
        void this.#syncThreadsOnOpen();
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

  #changeListing(threadId: string, change: ListingChange, ordered = false): Listed | undefined {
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
        this.sessions = ordered ? insertListingInOrder(current, change) : [change, ...current];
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
    const merged = mergeListing(current[index], change);
    next[index] = merged;
    this.sessions = next;
    return merged;
  }

  #syncListingReadState(threadId: string, updated: Listed | undefined): void {
    if (hub.isActivelyFocused(this.id, threadId)) void hub.markRead(this.id, threadId, updated);
    else if (updated) void hub.markUnread(this.id, threadId);
  }

  #handleNotification(notification: ServerNotification): void {
    switch (notification.method) {
      case "thread/started": {
        if (!standaloneThread(notification.params.thread)) break;
        this.#recordUpdatedAt(notification.params.thread);
        const listed = threadToListed(notification.params.thread);
        this.#unarchiveReads.get(listed.id)?.abort();
        this.#changeListing(listed.id, listed);
        break;
      }
      case "turn/started":
      case "turn/completed": {
        const { threadId, turn } = notification.params;
        const at = notification.method === "turn/started" ? turn.startedAt : turn.completedAt;
        const updated =
          at && Number.isFinite(at)
            ? this.#changeListing(threadId, { updated: at * 1000 })
            : this.sessions?.find((s) => s.id === threadId);
        this.#syncListingReadState(threadId, updated);
        break;
      }
      case "thread/status/changed": {
        const { threadId, status } = notification.params;
        this.#syncListingReadState(threadId, this.#changeListing(threadId, listedActivity(status)));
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
        this.#unarchiveReads.get(notification.params.threadId)?.abort();
        this.#changeListing(notification.params.threadId, null);
        void hub.forgetThreadState(this.id, notification.params.threadId);
        break;
      }
      case "thread/unarchived": {
        void this.#reconcileUnarchived(notification.params.threadId);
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

  authorize(token: string): void {
    this.#connector.authorize(token);
    this.#threadRefresh?.controller.abort();
    for (const controller of this.#unarchiveReads.values()) controller.abort();
    this.#unarchiveReads.clear();
    this.#hasFullList = false;
    this.#lastUpdatedAt = undefined;
    this.#token = token.trim();
    this.connection = "connecting";
    this.error = undefined;
  }

  close(): void {
    this.#threadRefresh?.controller.abort();
    for (const controller of this.#unarchiveReads.values()) controller.abort();
    this.#unarchiveReads.clear();
    this.#hasFullList = false;
    this.#lastUpdatedAt = undefined;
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
  #focusedThread?: { machineId: string; threadId: string };
  #pinVersion = $state(0);

  constructor() {
    try {
      this.#lastMachine = localStorage.getItem(lastMachineKey) ?? undefined;
    } catch {
      // Keep the selection for this tab when browser storage is unavailable.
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
    let restoreError: string | undefined;
    try {
      const response = await fetch(machinesEndpoint, { cache: "no-store" });
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      const payload = (await response.json()) as { machines?: unknown };
      if (!payload || !Array.isArray(payload.machines)) throw new Error("Invalid machines payload");
      const restored: Machine[] = [];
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
      if (restored.length) {
        this.machines = [...restored, ...this.machines];
        for (const machine of restored) machine.start();
      }
    } catch {
      restoreError = "Saved machines could not be read from the server.";
    }
    await this.#loadThreadStates();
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
      const response = await fetch(threadStatesEndpoint, { cache: "no-store" });
      if (!response.ok) return;
      const payload = (await response.json()) as { states?: unknown };
      if (!payload || !Array.isArray(payload.states)) return;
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
          this.threadStates.set(key, state);
          if (state.pinned) this.#pinVersion += 1;
        }
      }
    } catch {
      // Keep empty state map when server state cannot be fetched.
    }
  }

  #enqueueThreadWrite(machineId: string, threadId: string, op: QueuedThreadWrite): Promise<void> {
    const key = threadStateId(machineId, threadId);
    const existing = this.#threadWriteQueues.get(key);
    if (existing) {
      if (op.delete) {
        existing.pending = { delete: true };
      } else if (existing.pending && !existing.pending.delete) {
        existing.pending = { delete: false, patch: { ...existing.pending.patch, ...op.patch } };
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
          await this.#sendThreadWrite(machineId, threadId, next);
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
  ): Promise<void> {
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
      await fetch(
        url,
        op.delete
          ? { method: "DELETE" }
          : {
              method: "PUT",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ machineId, threadId, ...op.patch }),
            },
      );
    } catch {
      // Leave optimistic in-memory state intact on transient network failure.
    }
  }

  #setThreadState(state: ThreadCardState): void {
    const key = threadStateId(state.machineId, state.threadId);
    const wasPinned = !!this.threadStates.get(key)?.pinned;
    if (!state.pinned && !state.readAt && !state.stateKey && !state.unread)
      this.threadStates.delete(key);
    else this.threadStates.set(key, state);
    if (wasPinned !== !!state.pinned) this.#pinVersion += 1;
  }

  threadState(machineId: string, threadId: string): ThreadCardState | undefined {
    return this.threadStates.get(threadStateId(machineId, threadId));
  }

  isPinned(machineId: string, threadId: string): boolean {
    return !!this.threadState(machineId, threadId)?.pinned;
  }

  isUnread(machineId: string, thread: Listed): boolean {
    return isThreadUnread(thread, this.threadState(machineId, thread.id));
  }

  isActivelyFocused(machineId: string, threadId: string): boolean {
    return (
      isDocumentFocused() &&
      this.#focusedThread?.machineId === machineId &&
      this.#focusedThread?.threadId === threadId
    );
  }

  focusThread(machineId: string, threadId: string): void {
    this.#focusedThread = { machineId, threadId };
    const machine = this.machines.find((m) => m.id === machineId);
    const thread = machine?.sessions?.find((s) => s.id === threadId);
    void this.markRead(machineId, threadId, thread);
  }

  clearThreadFocus(): void {
    this.#focusedThread = undefined;
  }

  async togglePin(machineId: string, threadId: string): Promise<void> {
    const current = this.threadState(machineId, threadId);
    const pinned = !current?.pinned;
    const next: ThreadCardState = {
      machineId,
      threadId,
      ...current,
      pinned,
    };
    this.#setThreadState(next);
    await this.#enqueueThreadWrite(machineId, threadId, { delete: false, patch: { pinned } });
  }

  async markRead(machineId: string, threadId: string, thread?: Listed): Promise<void> {
    const current = this.threadState(machineId, threadId);
    const threadUpdated = thread?.updated ?? thread?.started ?? 0;
    const nextStateKey = thread ? threadStateKey(thread) : current?.stateKey;
    const readAt = Math.max(Date.now(), threadUpdated, current?.readAt ?? 0);
    if (
      current &&
      !current.unread &&
      current.stateKey === nextStateKey &&
      (current.readAt ?? 0) >= threadUpdated
    ) {
      return;
    }
    const patch: ThreadStatePatch = {
      readAt,
      ...(nextStateKey ? { stateKey: nextStateKey } : {}),
      unread: false,
    };
    const next: ThreadCardState = {
      machineId,
      threadId,
      ...(current?.pinned ? { pinned: true } : {}),
      ...patch,
    };
    this.#setThreadState(next);
    await this.#enqueueThreadWrite(machineId, threadId, { delete: false, patch });
  }

  async markUnread(machineId: string, threadId: string): Promise<void> {
    const current = this.threadState(machineId, threadId);
    if (current?.unread) return;
    const next: ThreadCardState = {
      machineId,
      threadId,
      ...current,
      unread: true,
    };
    this.#setThreadState(next);
    await this.#enqueueThreadWrite(machineId, threadId, { delete: false, patch: { unread: true } });
  }

  async forgetThreadState(machineId: string, threadId: string): Promise<void> {
    const key = threadStateId(machineId, threadId);
    const wasPinned = !!this.threadStates.get(key)?.pinned;
    this.threadStates.delete(key);
    if (wasPinned) this.#pinVersion += 1;
    if (
      this.#focusedThread?.machineId === machineId &&
      this.#focusedThread?.threadId === threadId
    ) {
      this.#focusedThread = undefined;
    }
    await this.#enqueueThreadWrite(machineId, threadId, { delete: true });
  }

  async #removeThread(
    owner: Machine,
    threadId: string,
    method: "thread/archive" | "thread/delete",
  ): Promise<string | undefined> {
    try {
      await owner.request(method, { threadId });
      owner.sessions = owner.sessions?.filter((s) => s.id !== threadId);
      await this.forgetThreadState(owner.id, threadId);
      if (view.machine === owner.id && view.session === threadId) {
        select(this.allMachines ? undefined : owner.id);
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

  threads = $derived.by(() => {
    void this.#pinVersion;
    const rows = this.allMachines
      ? this.machines.flatMap((owner) => owner.rows)
      : (this.selected?.rows.slice() ?? []);
    rows.sort((a, b) => {
      const pinDelta =
        Number(this.isPinned(b.owner.id, b.thread.id)) -
        Number(this.isPinned(a.owner.id, a.thread.id));
      if (pinDelta !== 0) return pinDelta;
      return (
        (b.thread.updated ?? b.thread.started ?? 0) - (a.thread.updated ?? a.thread.started ?? 0)
      );
    });
    return rows;
  });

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
    this.machines = this.machines.filter((machine) => machine.id !== id);
    let unpinned = false;
    for (const [key, state] of this.threadStates) {
      if (state.machineId === id) {
        if (state.pinned) unpinned = true;
        this.threadStates.delete(key);
      }
    }
    if (unpinned) this.#pinVersion += 1;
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

  async startOptions(
    machine: Machine,
  ): Promise<{ models: Model[]; defaultModel: string } | { error: string }> {
    try {
      const response = await machine.request<ModelListResponse>("model/list", {
        includeHidden: false,
      });
      const models = response.data ?? [];
      const visible = models.filter((m) => !m.hidden);
      const list = visible.length ? visible : models;
      const defaultEntry = list.find((m) => m.isDefault);
      return {
        models: list,
        defaultModel: defaultEntry ? defaultEntry.id || defaultEntry.model : "",
      };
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
      const config = start.effort ? { model_reasoning_effort: start.effort } : null;
      const params: ThreadStartParams = {
        cwd: start.workspace || null,
        model: start.model || null,
        ...(config ? { config } : {}),
      };
      const response = await machine.request<ThreadStartResponse>("thread/start", params, {
        signal,
      });
      return { response };
    } catch (error) {
      return { error: errorText(error, true) };
    }
  }
}

export const hub = new Hub();
