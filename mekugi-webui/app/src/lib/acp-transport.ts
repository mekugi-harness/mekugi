import type { AgentUiSnapshot } from "@codex-protocol/v2/AgentUiSnapshot";
import type { AgentUiPatch } from "@codex-protocol/v2/AgentUiPatch";
import { endpointURL, TransportError, type RPCErrorPayload } from "./transport";

export const acpSubprotocol = "mekugi.acp.v1" as const;

export type AcpConnection = "idle" | "connecting" | "open" | "unsupported" | "lost" | "required";

export interface AcpPromptCapabilities {
  image?: boolean;
  audio?: boolean;
  embeddedContext?: boolean;
}

export interface AcpMcpCapabilities {
  http?: boolean;
  sse?: boolean;
}

export interface AcpSessionCapabilities {
  list?: unknown;
  resume?: unknown;
  fork?: unknown;
  close?: unknown;
  setTitle?: unknown;
}

export interface AcpAgentCapabilities {
  loadSession?: boolean;
  promptCapabilities?: AcpPromptCapabilities;
  mcpCapabilities?: AcpMcpCapabilities;
  sessionCapabilities?: AcpSessionCapabilities;
  [key: string]: unknown;
}

export interface AcpAgentCatalog {
  models?: AcpModelState;
  modes?: AcpModeState;
  configOptions?: AcpConfigOption[];
}

export interface AcpAgentInfo {
  id: string;
  label: string;
  kind: "agy" | "acp";
  ready: boolean;
  error?: string;
  defaultCwd?: string;
  contextWindow?: number;
  contextWindowPercent?: number;
  agentInfo?: { name: string; version?: string };
  agentCapabilities?: AcpAgentCapabilities;
  authMethods?: unknown[];
  catalog?: AcpAgentCatalog;
}

export interface AcpInitializeResult {
  protocolVersion: string;
  agents: AcpAgentInfo[];
  wakeups?: Record<string, number>;
}

export interface AcpSessionSummary {
  sessionId: string;
  cwd?: string;
  title?: string;
  updatedAt?: string | number;
  _meta?: {
    pinned?: boolean;
    running?: boolean;
    alert?: boolean;
    unread?: boolean;
  };
}

export interface AcpSessionListResult {
  sessions: AcpSessionSummary[];
}

export interface AcpModeInfo {
  id: string;
  name: string;
  description?: string;
}

export interface AcpModeState {
  currentModeId?: string;
  availableModes?: AcpModeInfo[];
}

export interface AcpModelInfo {
  modelId: string;
  name: string;
  description?: string;
}

export interface AcpModelState {
  currentModelId?: string;
  availableModels?: AcpModelInfo[];
}

export interface AcpConfigOptionValue {
  value: string;
  name: string;
  description?: string;
}

export interface AcpConfigOptionGroup {
  group?: string;
  name: string;
  options: AcpConfigOptionValue[];
}

export interface AcpConfigOption {
  id: string;
  name: string;
  description?: string;
  category?: string;
  type?: string;
  currentValue: string;
  options?: (AcpConfigOptionValue | AcpConfigOptionGroup)[];
}

export interface AcpSessionNewResult {
  sessionId: string;
  modes?: AcpModeState;
  models?: AcpModelState;
  configOptions?: AcpConfigOption[];
  runtimeFlags?: string[];
}

import type { ThreadItem } from "./protocol";

export type AcpCodeModeOp =
  | { kind: "read"; path: string }
  | {
      kind: "edit";
      path: string;
      op: string;
      dest?: string;
      diff?: string;
      added?: number;
      removed?: number;
    }
  | { kind: "run"; command: string; workdir?: string; exitCode?: number; output?: string }
  | { kind: "image"; path: string }
  | { kind: "figure"; id: string; title: string };

export interface AcpHookData {
  event: string;
  status: "running" | "completed" | "failed" | "blocked" | "stopped";
  sourcePath?: string;
  command?: string;
  statusMessage?: string;
  text?: string;
  observedAt?: number;
}

export interface AcpSnapshotItem {
  ui?: AgentUiSnapshot;
  generation?: number;
  sequence?: number;
  streaming?: boolean;
  kind: "user" | "thought" | "assistant" | "tool" | "hook";
  id: string;
  text?: string;
  images?: Array<{ data?: string; mimeType?: string; uri?: string }>;
  hook?: AcpHookData;
  toolCallId?: string;
  name?: string;
  title?: string;
  toolKind?: string;
  status?: string;
  rawInput?: unknown;
  rawOutput?: unknown;
  content?: AcpToolContent[];
  locations?: AcpToolLocation[];
  meta?: Record<string, unknown>;
  mekugiItems?: ThreadItem[];
  mekugiOps?: AcpCodeModeOp[];
}

export interface AcpSessionSubagent {
  id: string;
  name: string;
  label: string;
  role?: string;
  state: "working" | "waiting" | "done" | "error" | "idle";
  activity?: string;
  context?: number;
  window?: number;
  lastResponse?: number;
}

export interface AcpSessionProcess {
  processId: string;
  mcpSessionId?: string;
  command: string;
  workdir?: string;
  stoppable?: boolean;
}

export interface AcpSessionRuntimeNotification {
  agentId: string;
  sessionId: string;
  activity?: string;
  working?: boolean;
  subagents?: AcpSessionSubagent[];
  processes?: AcpSessionProcess[];
}

export interface AcpSessionSnapshotResult {
  agentId: string;
  sessionId: string;
  attached: boolean;
  activeTurn: boolean;
  followUpSource?: string;
  turnStartedAt?: number;
  lastActivityAt?: number;
  totalItems: number;
  startIndex: number;
  hasEarlier: boolean;
  items: AcpSnapshotItem[];
  title?: string;
  cwd?: string;
  modes?: AcpModeState;
  models?: AcpModelState;
  configOptions?: AcpConfigOption[];
  availableCommands?: AcpAvailableCommand[];
  usage?: { used: number; size: number };
  runtimeFlags?: string[];
  activity?: string;
  working?: boolean;
  subagents?: AcpSessionSubagent[];
  processes?: AcpSessionProcess[];
  pendingPermissions: AcpPendingPermission[];
  queued?: AcpQueuedMessage[];
}

export interface AcpPermissionOption {
  optionId: string;
  name: string;
  kind: "allow_once" | "allow_always" | "reject_once" | "reject_always" | string;
}

export interface AcpPermissionToolCall {
  toolCallId?: string;
  title?: string;
  kind?: string;
  rawInput?: unknown;
}

export interface AcpPermissionRequestParams {
  sessionId: string;
  toolCall?: AcpPermissionToolCall;
  options: AcpPermissionOption[];
}

export interface AcpPendingPermission {
  requestId: string;
  agentId?: string;
  sessionId?: string;
  params: AcpPermissionRequestParams;
}

type AttachmentMeta = { "mekugi.dev/attachment"?: { name: string; placeholder?: string } };

export type AcpContentBlock =
  | { type: "audio"; data: string; mimeType: string; _meta?: AttachmentMeta }
  | { type: "text"; text: string }
  | { type: "image"; data: string; mimeType: string }
  | { type: "resource_link"; uri: string; name?: string; mimeType?: string }
  | {
      type: "resource";
      _meta?: AttachmentMeta;
      resource: {
        uri: string;
        text?: string;
        blob?: string;
        mimeType?: string;
      };
    };

export interface AcpToolLocation {
  path: string;
  line?: number;
}

export type AcpToolContent =
  | { type: "content"; content: AcpContentBlock }
  | { type: "diff"; path: string; oldText?: string | null; newText: string }
  | { type: "terminal"; terminalId: string };

export interface AcpPlanEntry {
  content: string;
  priority?: "high" | "medium" | "low" | string;
  status?: "pending" | "in_progress" | "completed" | string;
}

export interface AcpAvailableCommand {
  name: string;
  description?: string;
  input?: { hint?: string };
}

export interface AcpSessionUpdate {
  itemId?: string;
  messageId?: string;
  generation?: number;
  sequence?: number;
  streaming?: boolean;
  ui?: AgentUiPatch;
  hook?: AcpHookData;
  reset?: boolean;
  clear?: boolean;
  sessionUpdate: string;
  content?: AcpContentBlock | AcpToolContent[];
  toolCallId?: string;
  title?: string;
  kind?: string;
  status?: string;
  rawInput?: unknown;
  rawOutput?: unknown;
  locations?: AcpToolLocation[];
  entries?: AcpPlanEntry[];
  availableCommands?: AcpAvailableCommand[];
  currentModeId?: string;
  configOptions?: AcpConfigOption[];
  updatedAt?: string | number;
  mekugiItems?: ThreadItem[];
  mekugiOps?: AcpCodeModeOp[];
  [key: string]: unknown;
}

export interface AcpTurnUsage {
  inputTokens?: number;
  outputTokens?: number;
  cachedInputTokens?: number;
  reasoningTokens?: number;
  totalTokens?: number;
  costUsd?: number;
  durationMs?: number;
  [key: string]: unknown;
}

export interface AcpAgentQuotaWindow {
  label: string;
  usedPercent: number;
  resetsAt?: number | null;
}

export interface AcpAgentQuotaGroup {
  id: string;
  name: string;
  windows: AcpAgentQuotaWindow[];
}

export interface AcpAgentQuotaSnapshot {
  agentId: string;
  label: string;
  kind: "agy" | "acp";
  groups: AcpAgentQuotaGroup[];
  updatedAt: number;
}

export interface AcpAgentUsageResult {
  agents: AcpAgentQuotaSnapshot[];
}

export interface AcpQueuedImage {
  data: string;
  mimeType: string;
}

export interface AcpQueuedTextAttachment {
  name: string;
  text: string;
  source?: string;
}

export interface AcpQueuedMessage {
  id: string;
  text?: string;
  images?: AcpQueuedImage[];
  textAttachments?: AcpQueuedTextAttachment[];
  prompt: AcpContentBlock[];
  createdAt: number;
}

export interface AcpQueueAddResult {
  started?: boolean;
  item?: AcpQueuedMessage;
  queued: AcpQueuedMessage[];
}

export interface AcpQueueTakeResult {
  item: AcpQueuedMessage;
  queued: AcpQueuedMessage[];
}

export interface AcpQueueSteerResult {
  steered: boolean;
  queued: AcpQueuedMessage[];
}

export interface AcpPromptResult {
  stopReason?: string;
  _meta?: {
    antigravity?: {
      turnUsage?: AcpTurnUsage;
      [key: string]: unknown;
    };
    [key: string]: unknown;
  };
}

export type AcpNotification =
  | {
      method: "session/update";
      params: { agentId: string; sessionId: string; update: AcpSessionUpdate };
    }
  | {
      method: "bridge/permission/request";
      params: {
        agentId: string;
        sessionId: string;
        requestId: string;
        params: AcpPermissionRequestParams;
      };
    }
  | {
      method: "bridge/permission/resolved";
      params: { agentId: string; sessionId: string; requestId: string };
    }
  | {
      method: "bridge/agent/status";
      params: { agent: AcpAgentInfo };
    }
  | {
      method: "bridge/session/runtime";
      params: AcpSessionRuntimeNotification;
    }
  | {
      method: "bridge/agent/usage";
      params: AcpAgentQuotaSnapshot;
    }
  | {
      method: "bridge/session/queue/changed";
      params: { agentId: string; sessionId: string; queued: AcpQueuedMessage[] };
    }
  | {
      method: "bridge/session/prompt/started";
      params: {
        agentId: string;
        sessionId: string;
        text?: string;
        images?: AcpQueuedImage[];
        textAttachments?: AcpQueuedTextAttachment[];
      };
    }
  | {
      method: "bridge/session/turn/ended";
      params: {
        agentId: string;
        sessionId: string;
        followUpSource?: string;
        result?: AcpPromptResult;
        error?: string;
      };
    }
  | {
      method: "bridge/wakeups/changed";
      params: { nextAt: Record<string, number> };
    }
  | {
      method: "bridge/session/title/changed";
      params: { agentId: string; sessionId: string; title: string };
    }
  | {
      method: "bridge/session/cwd/changed";
      params: { agentId: string; sessionId: string; cwd: string };
    };

export interface AcpRequestOptions {
  onSent?: () => void;
  signal?: AbortSignal;
  timeoutMs?: number;
}

interface WireMessage {
  jsonrpc?: string;
  id?: string | number;
  method?: string;
  params?: unknown;
  result?: unknown;
  error?: RPCErrorPayload;
}

interface PendingRequest {
  resolve: (value: unknown) => void;
  reject: (error: TransportError) => void;
}

type StateListener = (state: AcpConnection, error?: TransportError) => void;
type OpenListener = (info: AcpInitializeResult) => void;
type NotificationListener = (notification: AcpNotification) => void;

export const FIGURE_ID_RE = /^[A-Za-z0-9_-]{4,64}$/;
const acpBackoff = (attempt: number) => Math.min(1000 * 2 ** attempt, 15_000);
const acpCanceled = () => new TransportError("The ACP request was canceled.", "canceled");
const acpUnreachable = "Cannot reach ACP bridge on this connector.";

function acpRemoteError(error: RPCErrorPayload, initialize = false): TransportError {
  const status = error.data?.status;
  if (status === 401)
    return new TransportError("This machine requires a valid bearer token.", "required", status);
  if (initialize && (status === 404 || error.code === -32601))
    return new TransportError("ACP is not enabled on this connector.", "incompatible", 404);
  return new TransportError(error.message || "ACP request failed.", "refused", status, error);
}

function defaultTimeoutMs(method: string): number | undefined {
  if (method === "session/prompt") return undefined;
  if (
    method === "session/new" ||
    method === "session/load" ||
    method === "session/resume" ||
    method === "bridge/session/snapshot"
  )
    return 60_000;
  return 20_000;
}

class AcpChannel {
  readonly ready: Promise<AcpInitializeResult>;
  readonly closedPromise: Promise<number | undefined>;
  #resolveClosed!: (code?: number) => void;
  #initialized = false;
  #opened = false;
  #socket: WebSocket;
  #closed = false;
  #nextId = 0;
  #pending = new Map<string, PendingRequest>();
  #onNotification?: NotificationListener;

  get closed(): boolean {
    return this.#closed;
  }

  constructor(endpoint: string, token: string, onNotification?: NotificationListener) {
    this.#onNotification = onNotification;
    this.closedPromise = new Promise<number | undefined>((resolve) => {
      this.#resolveClosed = resolve;
    });
    const url = new URL(endpoint + "/api/acp");
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    this.#socket = new WebSocket(url, acpSubprotocol);
    this.#socket.addEventListener("message", (event) => this.#receive(event.data));
    this.ready = new Promise<AcpInitializeResult>((resolve, reject) => {
      const timer = setTimeout(() => {
        reject(new TransportError(acpUnreachable, "network"));
        this.close();
      }, 10_000);
      const onCloseBeforeReady = () => {
        clearTimeout(timer);
        // Closing before WebSocket open typically indicates HTTP 404 or rejected upgrade.
        reject(
          this.#opened
            ? new TransportError(acpUnreachable, "network")
            : new TransportError("ACP is not available on this connector.", "incompatible", 404),
        );
      };
      this.#socket.addEventListener("close", onCloseBeforeReady, {
        once: true,
      });
      this.#socket.addEventListener(
        "open",
        () => {
          this.#opened = true;
          if (this.#socket.protocol && this.#socket.protocol !== acpSubprotocol) {
            clearTimeout(timer);
            this.#socket.removeEventListener("close", onCloseBeforeReady);
            reject(new TransportError("Incompatible ACP subprotocol.", "incompatible", 409));
            this.close();
            return;
          }
          void this.#dispatch<AcpInitializeResult>(
            "initialize",
            {
              token,
              clientInfo: { name: "mekugi-webui", version: "1.0" },
            },
            undefined,
            10_000,
          )
            .then((result) => {
              if (!result || !Array.isArray(result.agents)) {
                throw new TransportError("Invalid ACP initialize response.", "incompatible", 409);
              }
              this.#initialized = true;
              clearTimeout(timer);
              this.#socket.removeEventListener("close", onCloseBeforeReady);
              resolve(result);
            })
            .catch((error) => {
              clearTimeout(timer);
              this.#socket.removeEventListener("close", onCloseBeforeReady);
              reject(
                error instanceof TransportError
                  ? error
                  : new TransportError(acpUnreachable, "network"),
              );
              this.close();
            });
        },
        { once: true },
      );
    });
    this.#socket.addEventListener("error", () => this.close());
    this.#socket.addEventListener("close", (event) => this.close(event.code));
    void this.ready.catch(() => {});
  }

  close(code?: number): void {
    if (this.#closed) return;
    this.#closed = true;
    try {
      this.#socket.close();
    } catch {
      // Ignore already-closed sockets.
    }
    for (const pending of this.#pending.values()) {
      pending.reject(new TransportError(acpUnreachable, "network"));
    }
    this.#pending.clear();
    this.#resolveClosed(code);
  }

  async request<T>(method: string, params?: unknown, options?: AcpRequestOptions): Promise<T> {
    await waitForSignal(this.ready, options?.signal);
    if (options?.signal?.aborted) throw acpCanceled();
    return this.#dispatch<T>(method, params, options?.signal, options?.timeoutMs, options?.onSent);
  }

  #dispatch<T>(
    method: string,
    params?: unknown,
    signal?: AbortSignal,
    timeoutMs = defaultTimeoutMs(method),
    onSent?: () => void,
  ): Promise<T> {
    if (signal?.aborted) return Promise.reject(acpCanceled());
    if (this.#closed || this.#socket.readyState !== WebSocket.OPEN) {
      return Promise.reject(new TransportError(acpUnreachable, "network"));
    }
    const id = ++this.#nextId;
    const key = String(id);
    const payload =
      params === undefined
        ? { jsonrpc: "2.0", id, method }
        : { jsonrpc: "2.0", id, method, params };
    const encoded = JSON.stringify(payload);
    return new Promise<T>((resolve, reject) => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      const cleanup = () => {
        if (timer !== undefined) clearTimeout(timer);
        signal?.removeEventListener("abort", onAbort);
        this.#pending.delete(key);
      };
      const onAbort = () => {
        cleanup();
        reject(acpCanceled());
      };
      if (timeoutMs !== undefined) {
        timer = setTimeout(() => {
          cleanup();
          reject(new TransportError(`ACP request ${method} timed out.`, "network"));
        }, timeoutMs);
      }
      this.#pending.set(key, {
        resolve: (value) => {
          cleanup();
          resolve(value as T);
        },
        reject: (error) => {
          cleanup();
          reject(error);
        },
      });
      signal?.addEventListener("abort", onAbort, { once: true });
      try {
        this.#socket.send(encoded);
      } catch {
        this.close();
        return;
      }
      onSent?.();
    });
  }

  #receive(data: unknown): void {
    if (this.#closed) return;
    try {
      if (typeof data !== "string" || data.length > 64 * 1024 * 1024) return;
      const message = JSON.parse(data) as WireMessage;
      if (!message || typeof message !== "object" || Array.isArray(message)) return;
      const hasId = typeof message.id === "string" || typeof message.id === "number";
      const hasMethod = typeof message.method === "string";
      if (!this.#initialized && (!hasId || String(message.id) !== "1")) return;

      if (hasId && !hasMethod) {
        const pending = this.#pending.get(String(message.id));
        if (!pending) return;
        if (message.error) {
          pending.reject(acpRemoteError(message.error, String(message.id) === "1"));
        } else {
          pending.resolve(message.result);
        }
        return;
      }

      if (hasMethod && !hasId) {
        this.#onNotification?.({
          method: message.method,
          params: message.params,
        } as AcpNotification);
      }
    } catch {
      this.close();
    }
  }
}

function waitForSignal<T>(promise: Promise<T>, signal?: AbortSignal): Promise<T> {
  if (!signal) return promise;
  if (signal.aborted) return Promise.reject(acpCanceled());
  return new Promise((resolve, reject) => {
    const abort = () => reject(acpCanceled());
    signal.addEventListener("abort", abort, { once: true });
    promise.then(resolve, reject).finally(() => signal.removeEventListener("abort", abort));
  });
}

function sleep(ms: number | undefined, signal: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const finish = () => {
      if (timer !== undefined) clearTimeout(timer);
      signal.removeEventListener("abort", finish);
      resolve();
    };
    if (signal.aborted) return finish();
    signal.addEventListener("abort", finish, { once: true });
    if (ms !== undefined) timer = setTimeout(finish, ms);
  });
}

export class AcpConnector {
  readonly endpoint: string;
  #token: string;
  #lifetime = new AbortController();
  #disposed = false;
  #channel?: AcpChannel;
  #notifications = new Set<NotificationListener>();

  constructor(endpoint: string, token: string) {
    this.endpoint = endpointURL(endpoint);
    this.#token = token.trim();
  }

  get token(): string {
    return this.#token;
  }

  authorize(token: string): void {
    const next = token.trim();
    if (!next || this.#disposed) return;
    const previous = this.#lifetime;
    this.#token = next;
    this.#lifetime = new AbortController();
    previous.abort();
    this.#channel?.close();
    this.#channel = undefined;
  }

  close(): void {
    this.#disposed = true;
    this.#token = "";
    this.#lifetime.abort();
    this.#channel?.close();
    this.#channel = undefined;
    this.#notifications.clear();
  }

  onNotification(listener: NotificationListener): () => void {
    this.#notifications.add(listener);
    return () => this.#notifications.delete(listener);
  }

  #ensureChannel(): AcpChannel {
    if (!this.#channel || this.#channel.closed) {
      this.#channel = new AcpChannel(this.endpoint, this.#token, (notification) => {
        for (const listener of this.#notifications) listener(notification);
      });
    }
    return this.#channel;
  }

  connect(onState: StateListener, onOpen?: OpenListener): () => void {
    const controller = new AbortController();
    const run = async () => {
      let attempt = 0;
      let everOpened = false;
      while (!controller.signal.aborted && !this.#disposed) {
        const lifetime = this.#lifetime.signal;
        const signal = AbortSignal.any([controller.signal, lifetime]);
        if (!everOpened) onState("connecting");
        try {
          const channel = this.#ensureChannel();
          const info = await waitForSignal(channel.ready, signal);
          if (signal.aborted) continue;
          attempt = 0;
          everOpened = true;
          onState("open");
          onOpen?.(info);
          await waitForSignal(channel.closedPromise, signal);
          if (controller.signal.aborted || this.#disposed) return;
          if (lifetime !== this.#lifetime.signal) {
            everOpened = false;
            continue;
          }
          onState("lost", new TransportError(acpUnreachable, "network"));
          await sleep(acpBackoff(attempt++), signal);
        } catch (error) {
          if (controller.signal.aborted || this.#disposed) return;
          if (lifetime !== this.#lifetime.signal) {
            everOpened = false;
            continue;
          }
          const failure =
            error instanceof TransportError ? error : new TransportError(acpUnreachable, "network");
          if (failure.kind === "required") {
            onState("required", failure);
            await sleep(undefined, signal);
            continue;
          }
          if (!everOpened && (failure.kind === "incompatible" || failure.status === 404)) {
            // Connector does not have ACP enabled; stay silent until re-authorized or closed.
            onState("unsupported");
            await sleep(undefined, signal);
            continue;
          }
          onState("lost", failure);
          await sleep(acpBackoff(attempt++), signal);
        }
      }
    };
    void run();
    return () => controller.abort();
  }

  async request<T>(method: string, params?: unknown, options: AcpRequestOptions = {}): Promise<T> {
    if (this.#disposed || options.signal?.aborted) throw acpCanceled();
    const signal = AbortSignal.any([
      this.#lifetime.signal,
      ...(options.signal ? [options.signal] : []),
    ]);
    return this.#ensureChannel().request<T>(method, params, {
      ...options,
      signal,
    });
  }

  #postResource(kind: "file" | "markdown-image", body: URLSearchParams, signal: AbortSignal) {
    return fetch(`${this.endpoint}/api/acp/${kind}`, {
      method: "POST",
      headers: { Authorization: `Bearer ${this.#token}` },
      body,
      credentials: "omit",
      redirect: "error",
      cache: "no-store",
      signal: AbortSignal.any([signal, this.#lifetime.signal]),
    });
  }

  async fetchFile(
    agentId: string,
    sessionId: string,
    paths: string | string[],
    signal: AbortSignal,
  ) {
    const body = new URLSearchParams({ agentId, sessionId });
    if (typeof paths === "string") body.set("path", paths);
    else for (const path of paths) body.append("paths", path);
    const response = await this.#postResource("file", body, signal);
    if (!response.ok)
      throw new Error(
        response.status === 422
          ? "Preview requires a UTF-8 text file up to 8 MiB."
          : "The requested file is unavailable.",
      );
    return response.json();
  }

  async fetchMarkdownImage(
    agentId: string,
    sessionId: string,
    path: string,
    signal: AbortSignal,
  ): Promise<Blob> {
    // ACP has no retained remote copies. Never fetch a transcript URL directly.
    if (/^https?:\/\//i.test(path)) throw new Error("No saved image.");
    const response = await this.#postResource(
      "markdown-image",
      new URLSearchParams({ agentId, sessionId, path }),
      signal,
    );
    if (!response.ok) throw new Error("Image unavailable.");
    return response.blob();
  }

  async fetchFigure(id: string, signal?: AbortSignal): Promise<string> {
    if (!FIGURE_ID_RE.test(id)) {
      throw new TransportError("Invalid figure identifier.", "refused", 400);
    }
    if (this.#disposed || signal?.aborted) throw acpCanceled();
    const combined = AbortSignal.any([this.#lifetime.signal, ...(signal ? [signal] : [])]);
    try {
      const response = await fetch(`${this.endpoint}/api/acp/figures/${encodeURIComponent(id)}`, {
        method: "GET",
        headers: {
          Authorization: `Bearer ${this.#token}`,
        },
        credentials: "omit",
        redirect: "error",
        cache: "no-store",
        signal: combined,
      });
      if (!response.ok) {
        throw new TransportError(
          `Could not load figure (${response.status}).`,
          response.status === 401 ? "required" : "refused",
          response.status,
        );
      }
      return await response.text();
    } catch (error) {
      if (combined.aborted) throw acpCanceled();
      if (error instanceof TransportError) throw error;
      throw new TransportError(acpUnreachable, "network");
    }
  }

  async fetchAgentUsage(
    agentId?: string,
    refresh = false,
    signal?: AbortSignal,
  ): Promise<AcpAgentUsageResult> {
    return await this.request<AcpAgentUsageResult>(
      "bridge/agent/usage",
      {
        ...(agentId ? { agentId } : {}),
        ...(refresh ? { refresh: true } : {}),
      },
      { signal, timeoutMs: 35_000 },
    );
  }

  async fetchAgentCatalog(
    agentId: string,
    cwd?: string,
    signal?: AbortSignal,
  ): Promise<AcpAgentCatalog> {
    return await this.request<AcpAgentCatalog>(
      "bridge/agent/catalog",
      cwd ? { agentId, cwd } : { agentId },
      { signal },
    );
  }

  async searchFiles(cwd: string, query: string, signal?: AbortSignal): Promise<string[]> {
    const result = await this.request<{ paths?: string[] }>(
      "bridge/files/search",
      { cwd, query },
      { signal },
    );
    return Array.isArray(result?.paths) ? result.paths : [];
  }
}
