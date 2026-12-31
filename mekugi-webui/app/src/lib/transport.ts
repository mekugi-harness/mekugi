import {
  protocolVersion,
  subprotocol,
  type ClientNotification,
  type InitializeParams,
  type InitializeResponse,
  type RemoteHumanMethod,
  type RequestId,
  type ResourceRequest,
  type SecretRequest,
  type ShellGuardRequestSecretResponse,
  type ServerNotification,
  type ServerRequest,
  type TurnStartParams,
  type TurnSteerParams,
} from "./protocol";

export type { RemoteHumanMethod, ServerNotification, ServerRequest } from "./protocol";

export type Connection =
  | "connecting"
  | "open"
  | "reconnecting"
  | "disconnected"
  | "lost"
  | "required"
  | "incompatible";
export interface RequestOptions {
  signal?: AbortSignal;
}
export type ResourceKind = "content" | "file" | "image" | "attachment-image" | "gemini/accounts";
type StateListener = (state: Connection, error?: TransportError) => void;
type OpenListener = (info: InitializeResponse) => void;
type NotificationListener = (notification: ServerNotification) => void;
type ServerRequestListener = (request: ServerRequest) => void;

export interface RPCErrorPayload {
  code: number;
  message: string;
  data?: {
    status?: number;
    outcome?: string;
    reason?: string;
    threadId?: string;
  };
}

interface WireMessage {
  jsonrpc?: string;
  id?: RequestId;
  method?: string;
  params?: unknown;
  result?: unknown;
  error?: RPCErrorPayload;
}

export class TransportError extends Error {
  readonly kind: "network" | "unknown" | "required" | "incompatible" | "refused" | "canceled";
  readonly status?: number;
  readonly rpcError?: RPCErrorPayload;
  constructor(
    message: string,
    kind: TransportError["kind"],
    status?: number,
    rpcError?: RPCErrorPayload,
  ) {
    super(message);
    this.kind = kind;
    this.status = status;
    this.rpcError = rpcError;
  }
}

export const unknownOutcome =
  "The request outcome is unknown. Check this machine's session before submitting again. Nothing was retried.";
export const unreachable =
  "Cannot reach this machine's connector. Check its address and allowed UI origin.";
const backoff = (attempt: number): number => Math.min(1000 * 2 ** attempt, 15_000);
const canceled = (): TransportError =>
  new TransportError("The browser request was canceled.", "canceled");

export function errorText(error: unknown, mutation = false): string {
  return error instanceof TransportError ? error.message : mutation ? unknownOutcome : unreachable;
}

// getRandomValues remains available when the UI is served over plain HTTP.
export function newIdentity(): string {
  return crypto.getRandomValues(new Uint32Array(4)).join("-");
}

export function endpointURL(endpoint: string): string {
  let url: URL;
  try {
    url = new URL(endpoint);
  } catch {
    throw new Error("Enter an absolute HTTP or HTTPS connector URL.");
  }
  if (
    !["http:", "https:"].includes(url.protocol) ||
    url.username ||
    url.password ||
    url.search ||
    url.hash
  )
    throw new Error(
      "Use an HTTP or HTTPS connector URL without credentials, query parameters or a fragment.",
    );
  return url.href.replace(/\/+$/, "");
}

function remoteError(error: RPCErrorPayload, initialize = false): TransportError {
  const status = error.data?.status;
  if (status === 401)
    return new TransportError("This machine requires a valid bearer token.", "required", status);
  if (initialize && status === 409)
    return new TransportError(
      "This connector uses an incompatible Mekugi protocol.",
      "incompatible",
      status,
    );
  if (error.data?.outcome === "unknown")
    return new TransportError(`${error.message} ${unknownOutcome}`, "unknown", status);
  return new TransportError(error.message, "refused", status, error);
}

const READ_ONLY_METHODS = new Set<RemoteHumanMethod>([
  "thread/revert/preview",
  "initialize",
  "account/rateLimits/read",
  "model/list",
  "permissionProfile/list",
  "profile/list",
  "skills/list",
  "hooks/list",
  "featureUse/read",
  "server/diagnostics",
  "thread/list",
  "thread/presets/list",
  "thread/subtree/list",
  "thread/changes/read",
  "thread/files/search",
  "thread/backgroundTerminals/list",
  "thread/context/read",
  "thread/read",
  "thread/turns/list",
  "thread/queue/list",
  "thread/prediction/request",
  "thread/sample/cancel",
]);

function readOnly(method: RemoteHumanMethod): boolean {
  return READ_ONLY_METHODS.has(method);
}

interface Pending {
  mutation: boolean;
  result: (value: unknown) => void;
  fail: (error: TransportError) => void;
}

type HandshakeParams = InitializeParams & { token: string };
type PromptListener = (
  pending: Iterable<ThreadPromptRequest>,
  resolved?: ThreadPromptRequest,
) => void;
export type ThreadPromptRequest = Extract<
  ServerRequest,
  {
    method:
      | "item/commandExecution/requestApproval"
      | "item/fileChange/requestApproval"
      | "mcpServer/elicitation/request"
      | "item/tool/requestUserInput"
      | "shellGuard/requestApproval"
      | "shellGuard/requestSecret";
  }
>;

function isThreadPromptRequest(request: ServerRequest): request is ThreadPromptRequest {
  return (
    request.method === "item/commandExecution/requestApproval" ||
    request.method === "item/fileChange/requestApproval" ||
    request.method === "mcpServer/elicitation/request" ||
    request.method === "item/tool/requestUserInput" ||
    request.method === "shellGuard/requestApproval" ||
    request.method === "shellGuard/requestSecret"
  );
}

// The connector can sit behind a TLS terminator. Check both browser-facing
// origins, not the Unix socket or the proxy's upstream connection.
export function canProvideSecret(endpoint: string): boolean {
  if (!globalThis.isSecureContext) return false;
  const { protocol, hostname } = new URL(endpoint);
  return (
    protocol === "https:" ||
    hostname === "localhost" ||
    hostname === "[::1]" ||
    /^127\.\d+\.\d+\.\d+$/.test(hostname)
  );
}

// One physical WebSocket connection speaking native mekugi-app-server JSON-RPC
// through mekugi connector (/api/control, subprotocol mekugi.control.v9).
class Channel {
  readonly ready: Promise<InitializeResponse>;
  readonly closedPromise: Promise<number | undefined>;
  #resolveClosed!: (code?: number) => void;
  #initialized = false;
  #socket: WebSocket;
  #closed = false;
  #next = 0;
  #received = 0;
  #pending = new Map<string, Pending>();
  #pendingPrompts = new Map<RequestId, ThreadPromptRequest>();
  #retiringPromptThreads = new Map<string, Promise<void>>();
  #onNotification?: NotificationListener;
  #onServerRequest?: ServerRequestListener;

  get closed(): boolean {
    return this.#closed;
  }

  constructor(
    endpoint: string,
    token: string,
    onNotification?: NotificationListener,
    onServerRequest?: ServerRequestListener,
    private readonly onPrompts?: PromptListener,
  ) {
    this.#onNotification = onNotification;
    this.#onServerRequest = onServerRequest;
    this.closedPromise = new Promise<number | undefined>((resolve) => {
      this.#resolveClosed = resolve;
    });
    const url = new URL(endpoint + "/api/control");
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    this.#socket = new WebSocket(url, subprotocol);
    this.#socket.addEventListener("message", (message) => this.#receive(message.data));
    this.ready = new Promise<InitializeResponse>((resolve, reject) => {
      const timer = setTimeout(() => this.close(), 10_000);
      const fail = () => {
        clearTimeout(timer);
        reject(new TransportError(unreachable, "network"));
      };
      this.#socket.addEventListener("close", fail, { once: true });
      this.#socket.addEventListener(
        "open",
        () => {
          if (this.#socket.protocol !== subprotocol) {
            clearTimeout(timer);
            reject(
              new TransportError(
                "This connector uses an incompatible Mekugi protocol.",
                "incompatible",
              ),
            );
            this.close();
            return;
          }
          const params: HandshakeParams = {
            clientInfo: { name: "mekugi-webui", title: "Mekugi WebUI", version: protocolVersion },
            capabilities: {
              experimentalApi: true,
              requiredHumanApproval: true,
              requestAttestation: false,
              optOutNotificationMethods: null,
            },
            token,
          };
          void this.#dispatch<InitializeResponse>("initialize", params)
            .then((result) => {
              if (!result || typeof result.userAgent !== "string")
                throw new TransportError(
                  "This connector uses an incompatible Mekugi protocol.",
                  "incompatible",
                );
              this.#initialized = true;
              const initialized: ClientNotification = { method: "initialized" };
              this.#sendRaw({ jsonrpc: "2.0", ...initialized });
              clearTimeout(timer);
              this.#socket.removeEventListener("close", fail);
              resolve(result);
            })
            .catch((error) => {
              clearTimeout(timer);
              this.#socket.removeEventListener("close", fail);
              reject(
                error instanceof TransportError
                  ? error
                  : new TransportError(unreachable, "network"),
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
    this.#socket.close();
    for (const pending of this.#pending.values())
      pending.fail(
        new TransportError(
          pending.mutation ? unknownOutcome : unreachable,
          pending.mutation ? "unknown" : "network",
        ),
      );
    this.#pending.clear();
    this.#pendingPrompts.clear();
    this.onPrompts?.([]);
    this.#retiringPromptThreads.clear();
    this.#resolveClosed(code);
  }

  async request<T>(method: RemoteHumanMethod, params?: unknown, signal?: AbortSignal): Promise<T> {
    await waitFor(this.ready, signal);
    if (signal?.aborted) throw canceled();
    return this.#dispatch<T>(method, params, signal);
  }

  respondSecret(request: SecretRequest, secret: string | null): boolean {
    // IDs can be reused after reconnect. Only answer the original live request.
    if (this.#pendingPrompts.get(request.id) !== request) return false;
    const result: ShellGuardRequestSecretResponse = {
      decision: secret === null ? "decline" : "provide",
      secret,
      reason: null,
    };
    if (!this.#sendRaw({ jsonrpc: "2.0", id: request.id, result })) return false;
    this.#resolvePrompt(request.id);
    return true;
  }

  respond(id: RequestId, result: unknown): void {
    this.#sendRaw({ jsonrpc: "2.0", id, result });
    this.#resolvePrompt(id);
  }

  respondError(id: RequestId, code: number, message: string): void {
    this.#sendRaw({ jsonrpc: "2.0", id, error: { code, message } });
    this.#resolvePrompt(id);
  }

  #resolvePrompt(id: RequestId): void {
    const prompt = this.#pendingPrompts.get(id);
    if (!prompt) return;
    this.#pendingPrompts.delete(id);
    this.onPrompts?.(this.#pendingPrompts.values(), prompt);
  }

  replayServerRequests(listener: ServerRequestListener): void {
    for (const request of this.#pendingPrompts.values()) listener(request);
  }

  retireThreadPrompts(threadId: string, done: Promise<void>): void {
    // Teardown can wait on an in-flight resume. Drop that subscription's
    // prompts now and ignore any it still delivers before teardown completes.
    this.#retiringPromptThreads.set(threadId, done);
    this.#forgetThreadPrompts(threadId);
    const finish = () => {
      if (this.#retiringPromptThreads.get(threadId) === done)
        this.#retiringPromptThreads.delete(threadId);
    };
    void done.then(finish, finish);
  }

  #forgetThreadPrompts(threadId: string): void {
    for (const [id, request] of this.#pendingPrompts) {
      if (request.params.threadId === threadId) this.#pendingPrompts.delete(id);
    }
    this.onPrompts?.(this.#pendingPrompts.values());
  }

  #sendRaw(payload: unknown): boolean {
    if (this.#closed || this.#socket.readyState !== WebSocket.OPEN) return false;
    try {
      this.#socket.send(JSON.stringify(payload));
      return true;
    } catch {
      this.close();
      return false;
    }
  }

  #dispatch<T>(method: RemoteHumanMethod, params?: unknown, signal?: AbortSignal): Promise<T> {
    if (signal?.aborted) return Promise.reject(canceled());
    if (this.#closed || this.#socket.readyState !== WebSocket.OPEN)
      return Promise.reject(new TransportError(unreachable, "network"));
    if (this.#pending.size >= 32 || this.#socket.bufferedAmount > 48 * 1024 * 1024)
      return Promise.reject(
        new TransportError(
          "This connection is busy. Wait for its pending requests.",
          "refused",
          503,
        ),
      );
    const id = String(++this.#next);
    const encoded = JSON.stringify(
      params === undefined
        ? { jsonrpc: "2.0", id, method }
        : { jsonrpc: "2.0", id, method, params },
    );
    const mutation = !readOnly(method);
    return new Promise<T>((resolve, reject) => {
      const finish = () => {
        clearTimeout(timer);
        signal?.removeEventListener("abort", abort);
        this.#pending.delete(id);
      };
      const abort = () => {
        finish();
        if (method === "thread/prediction/request") {
          this.#sendRaw({
            jsonrpc: "2.0",
            id: String(++this.#next),
            method: "thread/sample/cancel",
            params: { requestId: id },
          });
        }
        reject(mutation ? new TransportError(unknownOutcome, "unknown") : canceled());
      };
      const received = this.#received;
      const timer = setTimeout(
        () => {
          // A half-open socket can still report OPEN after the tab resumes.
          // Use the existing thread sync as a liveness check. A slow list
          // alone is not a disconnect if other traffic is still arriving.
          if (
            this.#received === received &&
            (method === "thread/list" || method === "turn/start" || method === "turn/steer")
          )
            this.close();
          else abort();
        },
        mutation ? 120_000 : 15_000,
      );
      this.#pending.set(id, {
        mutation,
        result: (value) => {
          finish();
          resolve(value as T);
        },
        fail: (error) => {
          finish();
          reject(error);
        },
      });
      signal?.addEventListener("abort", abort, { once: true });
      try {
        this.#socket.send(encoded);
      } catch {
        this.close();
      }
    });
  }

  #receive(data: unknown): void {
    if (this.#closed) return;
    this.#received++;
    let message: WireMessage;
    try {
      if (typeof data !== "string" || data.length > 64 * 1024 * 1024)
        throw new Error("Invalid frame");
      message = JSON.parse(data) as WireMessage;
      if (!message || typeof message !== "object" || Array.isArray(message))
        throw new Error("Invalid RPC");
      // mekugi-app-server omits "jsonrpc" while connector refusals include "jsonrpc": "2.0".
      if (message.jsonrpc !== undefined && message.jsonrpc !== "2.0")
        throw new Error("Invalid RPC version");
      const hasId = typeof message.id === "string" || typeof message.id === "number";
      const hasMethod = typeof message.method === "string";
      if (!this.#initialized && (!hasId || String(message.id) !== "1"))
        throw new Error("Message before initialization");

      // Server -> Client request (has both id and method)
      if (hasId && hasMethod) {
        const request = {
          id: message.id!,
          method: message.method!,
          params: message.params,
        } as ServerRequest;
        // Native resume may resend a request that this channel already delivered.
        if (isThreadPromptRequest(request)) {
          if (
            this.#retiringPromptThreads.has(request.params.threadId) ||
            this.#pendingPrompts.has(request.id)
          )
            return;
          this.#pendingPrompts.set(request.id, request);
          this.onPrompts?.(this.#pendingPrompts.values());
        }
        this.#onServerRequest?.(request);
        return;
      }

      // Response to a Client -> Server request (has id, no method)
      if (hasId) {
        const pending = this.#pending.get(String(message.id));
        if (!pending) return;
        if (message.error) pending.fail(remoteError(message.error, String(message.id) === "1"));
        else if ("result" in message) pending.result(message.result);
        else throw new Error("Missing result");
        return;
      }

      // Server -> Client notification (has method, no id)
      if (hasMethod) {
        const notification = {
          method: message.method!,
          params: message.params,
        } as ServerNotification;
        if (notification.method === "serverRequest/resolved") {
          const { requestId, threadId } = notification.params;
          if (this.#pendingPrompts.get(requestId)?.params.threadId === threadId)
            this.#resolvePrompt(requestId);
        } else if (
          notification.method === "thread/closed" ||
          notification.method === "thread/archived" ||
          notification.method === "thread/deleted"
        ) {
          this.#forgetThreadPrompts(notification.params.threadId);
        }
        this.#onNotification?.(notification);
        return;
      }

      throw new Error("Unexpected RPC message");
    } catch {
      this.close();
    }
  }
}

function waitFor<T>(promise: Promise<T>, signal?: AbortSignal): Promise<T> {
  if (!signal) return promise;
  if (signal.aborted) return Promise.reject(canceled());
  return new Promise((resolve, reject) => {
    const abort = () => reject(canceled());
    signal.addEventListener("abort", abort, { once: true });
    promise.then(resolve, reject).finally(() => signal.removeEventListener("abort", abort));
  });
}

function attachmentBearing(method: RemoteHumanMethod, params: unknown): boolean {
  if (method !== "turn/start" && method !== "turn/steer" && method !== "thread/queue/add")
    return false;
  const input = (params as TurnStartParams | TurnSteerParams | undefined)?.input;
  return !!input?.some(
    (item) => item.type === "image" || item.type === "file" || item.type === "audio",
  );
}

type NativeTarget = { profile?: string } | { thread: string };
export type DictationTarget = NativeTarget | { agentId: string } | { geminiAccountId: string };
export type DictationRequest = DictationTarget | { prewarm: NativeTarget };

export class Connector {
  readonly endpoint: string;
  #token: string;
  #lifetime = new AbortController();
  #disposed = false;
  #shared?: Channel;
  #bulk?: Channel;
  #notifications = new Set<NotificationListener>();
  #serverRequests = new Set<ServerRequestListener>();

  constructor(
    endpoint: string,
    token: string,
    private readonly onPrompts?: PromptListener,
  ) {
    this.endpoint = endpointURL(endpoint);
    this.#token = this.#credential(token);
  }

  #credential(token: string): string {
    const value = token.trim();
    if (!value || /\s/.test(value)) throw new Error("Enter this machine's bearer token.");
    return value;
  }

  dictate(target: DictationRequest): WebSocket {
    const signal = this.#lifetime.signal;
    signal.throwIfAborted();
    const url = new URL(this.endpoint + "/api/dictation");
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    const protocol = "mekugi.dictation.v1";
    const socket = new WebSocket(url, protocol);
    const close = () => socket.close();
    signal.addEventListener("abort", close, { once: true });
    socket.addEventListener("open", () => {
      if (signal.aborted || socket.protocol !== protocol) return close();
      socket.send(
        JSON.stringify({
          jsonrpc: "2.0",
          id: 1,
          method: "initialize",
          params: { ...target, token: this.#token },
        }),
      );
    });
    socket.addEventListener("close", () => signal.removeEventListener("abort", close));
    return socket;
  }

  authorize(token: string): void {
    const value = this.#credential(token);
    if (this.#disposed) throw new Error("This machine connection was removed.");
    const previous = this.#lifetime;
    this.#token = value;
    this.#lifetime = new AbortController();
    previous.abort();
    this.#shared?.close();
    this.#shared = undefined;
    this.#bulk?.close();
    this.#bulk = undefined;
  }

  close(): void {
    this.#disposed = true;
    this.#token = "";
    this.#lifetime.abort();
    this.#shared?.close();
    this.#bulk?.close();
    this.#notifications.clear();
    this.#serverRequests.clear();
  }

  onNotification(listener: NotificationListener): () => void {
    this.#notifications.add(listener);
    return () => this.#notifications.delete(listener);
  }

  onServerRequest(listener: ServerRequestListener): () => void {
    this.#serverRequests.add(listener);
    this.#shared?.replayServerRequests(listener);
    return () => this.#serverRequests.delete(listener);
  }

  retireThreadPrompts(threadId: string, done: Promise<void>): void {
    if (this.#shared && !this.#shared.closed) this.#shared.retireThreadPrompts(threadId, done);
  }

  respondSecret(request: SecretRequest, secret: string | null): boolean {
    if (secret !== null && (!secret || !canProvideSecret(this.endpoint))) return false;
    return this.#shared?.respondSecret(request, secret) ?? false;
  }

  respond(id: RequestId, result: unknown): void {
    this.#shared?.respond(id, result);
  }

  respondError(id: RequestId, code: number, message: string): void {
    this.#shared?.respondError(id, code, message);
  }

  #channel(): Channel {
    if (!this.#shared || this.#shared.closed) {
      this.#shared = new Channel(
        this.endpoint,
        this.#token,
        (notification) => {
          for (const listener of this.#notifications) listener(notification);
        },
        (request) => {
          for (const listener of this.#serverRequests) listener(request);
        },
        this.onPrompts,
      );
    }
    return this.#shared;
  }

  connect(state: StateListener, onOpen?: OpenListener): () => void {
    const controller = new AbortController();
    const run = async () => {
      let attempt = 0;
      let restart = false;
      while (!controller.signal.aborted && !this.#disposed) {
        const lifetime = this.#lifetime.signal;
        const signal = AbortSignal.any([controller.signal, lifetime]);
        if (!restart) state("connecting");
        try {
          const channel = this.#channel();
          const info = await waitFor(channel.ready, signal);
          if (signal.aborted) continue;
          attempt = 0;
          restart = false;
          state("open");
          onOpen?.(info);
          const closeCode = await waitFor(channel.closedPromise, signal);
          if (controller.signal.aborted || this.#disposed) return;
          if (lifetime !== this.#lifetime.signal) continue;
          restart = closeCode === 1012;
          if (restart) state("reconnecting");
          else state("lost", new TransportError(unreachable, "network"));
          await pause(backoff(attempt++), signal);
        } catch (error) {
          if (controller.signal.aborted || this.#disposed) return;
          if (lifetime !== this.#lifetime.signal) continue;
          const failure =
            error instanceof TransportError ? error : new TransportError(unreachable, "network");
          const blocked = failure.kind === "required" || failure.kind === "incompatible";
          if (restart && (failure.kind === "network" || failure.status === 502)) {
            if (attempt >= 3) {
              state("disconnected", failure);
              await pause(undefined, signal);
              restart = false;
              attempt = 0;
            } else await pause(backoff(attempt++), signal);
            continue;
          }
          restart = false;
          state(blocked ? (failure.kind as "required" | "incompatible") : "lost", failure);
          await pause(blocked ? undefined : backoff(attempt++), signal);
        }
      }
    };
    void run();
    return () => controller.abort();
  }

  async request<T>(
    method: RemoteHumanMethod,
    params?: unknown,
    options: RequestOptions = {},
  ): Promise<T> {
    if (this.#disposed || options.signal?.aborted) throw canceled();
    const signal = AbortSignal.any([
      this.#lifetime.signal,
      ...(options.signal ? [options.signal] : []),
    ]);
    if (!attachmentBearing(method, params))
      return this.#channel().request<T>(method, params, signal);
    if (!this.#bulk || this.#bulk.closed) this.#bulk = new Channel(this.endpoint, this.#token);
    return this.#bulk.request<T>(method, params, signal);
  }

  async resource<T>(
    kind: ResourceKind,
    params: ResourceRequest,
    options: RequestOptions = {},
  ): Promise<T> {
    if (this.#disposed || options.signal?.aborted) throw canceled();
    const signal = AbortSignal.any([
      this.#lifetime.signal,
      ...(options.signal ? [options.signal] : []),
    ]);
    try {
      const response = await fetch(`${this.endpoint}/api/resources/${kind}`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${this.#token}`,
          "Content-Type": "application/json",
          "Mekugi-Protocol": protocolVersion,
        },
        body: JSON.stringify(params),
        credentials: "omit",
        redirect: "error",
        cache: "no-store",
        signal,
      });
      if (kind === "gemini/accounts" && response.status === 502)
        throw new TransportError(
          "Check Google sign-in and the Mekugi Devbox connection.",
          "refused",
          502,
        );
      if (!response.ok) throw await resourceError(response);
      const json =
        kind === "gemini/accounts" ||
        kind === "content" ||
        kind === "file" ||
        (kind === "attachment-image" && params.body && "probe" in params.body && params.body.probe);
      return (await (json ? response.json() : response.blob())) as T;
    } catch (error) {
      if (signal.aborted) throw canceled();
      if (error instanceof TransportError) throw error;
      throw new TransportError(unreachable, "network");
    }
  }
}

async function resourceError(response: Response): Promise<TransportError> {
  if (response.headers.get("Content-Type")?.includes("application/json"))
    return remoteError((await response.json()) as RPCErrorPayload);
  if (response.status === 401)
    return new TransportError("This machine requires a valid bearer token.", "required", 401);
  if (response.status === 409)
    return new TransportError(
      "This connector uses an incompatible Mekugi protocol.",
      "incompatible",
      409,
    );
  return new TransportError(
    "The resource could not be read from this machine.",
    "refused",
    response.status,
  );
}

function pause(milliseconds: number | undefined, signal: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const finish = () => {
      clearTimeout(timer);
      signal.removeEventListener("abort", finish);
      resolve();
    };
    if (signal.aborted) return finish();
    signal.addEventListener("abort", finish, { once: true });
    if (milliseconds !== undefined) timer = setTimeout(finish, milliseconds);
  });
}

export interface Selection {
  provider?: "gemini-web";
  allMachines?: boolean;
  machine?: string;
  newThread?: boolean;
  session?: string;
  agent?: string;
  acpAgent?: string;
  acpSession?: string;
  newAcp?: boolean;
  message?: string;
  fromThread?: string;
  model?: string;
  effort?: string;
  profile?: string;
  cwd?: string;
}

export const EMPTY_SELECTION: Selection = {
  provider: undefined,
  allMachines: undefined,
  machine: undefined,
  newThread: false,
  session: undefined,
  agent: undefined,
  acpAgent: undefined,
  acpSession: undefined,
  newAcp: false,
  message: undefined,
  fromThread: undefined,
  model: undefined,
  effort: undefined,
  profile: undefined,
  cwd: undefined,
};

export function selectionHash(selection: Selection): string {
  const params = new URLSearchParams();
  if (selection.machine) params.set("machine", selection.machine);
  if (selection.machine && selection.acpAgent) {
    params.set("acp", selection.acpAgent);
    if (selection.acpSession) params.set("session", selection.acpSession);
    else if (selection.newAcp) params.set("new", "1");
    if (selection.allMachines && (selection.acpSession || selection.newAcp))
      params.set("scope", "all");
    return params.size ? `#${params}` : "";
  }
  if (selection.machine && selection.newThread && !selection.session) {
    params.set("new", "1");
    if (selection.provider) params.set("provider", selection.provider);
  }
  if (selection.machine && selection.session) params.set("thread", selection.session);
  if (selection.machine && selection.allMachines && (selection.session || selection.newThread))
    params.set("scope", "all");
  if (selection.machine && selection.session && selection.agent && selection.agent !== "/root")
    params.set("agent", selection.agent);
  return params.size ? `#${params}` : "";
}

export function parseSelection(hash: string): Selection {
  const params = new URLSearchParams(hash.replace(/^#/, ""));
  const machine = params.get("machine") || undefined;
  const acpAgent = machine ? params.get("acp") || undefined : undefined;
  const acpSession = acpAgent ? params.get("session") || undefined : undefined;
  const newAcp = !!acpAgent && !acpSession && params.get("new") === "1";
  const session = machine && !acpAgent ? params.get("thread") || undefined : undefined;
  const agent = session ? params.get("agent") || undefined : undefined;
  const newThread = !!machine && !acpAgent && !session && params.get("new") === "1";
  const scoped = !!(session || newThread || acpSession || newAcp);
  const composing = !!(newThread || newAcp);
  const message = scoped ? params.get("message") || undefined : undefined;
  const fromThread = newThread ? params.get("from") || undefined : undefined;
  const model = composing ? params.get("model") || undefined : undefined;
  const effort = composing ? params.get("effort") || undefined : undefined;
  const profile = newThread ? params.get("profile") || undefined : undefined;
  const cwd = composing ? params.get("cwd") || undefined : undefined;
  return {
    ...(params.get("scope") === "all" && scoped ? { allMachines: true } : {}),
    machine,
    newThread,
    session,
    agent: agent === "/root" ? undefined : agent,
    ...(acpAgent ? { acpAgent } : {}),
    ...(acpSession ? { acpSession } : {}),
    ...(newAcp ? { newAcp: true } : {}),
    ...(message ? { message } : {}),
    ...(newThread && params.get("provider") === "gemini-web" ? { provider: "gemini-web" } : {}),
    ...(fromThread ? { fromThread } : {}),
    ...(model ? { model } : {}),
    ...(effort ? { effort } : {}),
    ...(profile ? { profile } : {}),
    ...(cwd ? { cwd } : {}),
  };
}
