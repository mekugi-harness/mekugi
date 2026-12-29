/**
 * ADR-0005 thin NDJSON stdio turn runner for native `gemini-web` threads in
 * `mekugi-app-server`.
 *
 * Reuses `GeminiWebClient` transport while keeping `mekugi-app-server`
 * (`codex-state` SQLite + standard `rollout-*.jsonl`) as the single source of truth.
 */

import {
  ConversationGoneError,
  GeminiWebClient,
  type GeminiBootstrap,
  type GeminiContinuation,
  type GeminiUploadedAttachment,
  type GeminiUsageLimits,
} from "./gemini-web";
import { MultiAccountCookieStore } from "./gemini-cookies";
import { GeminiSpeech } from "./gemini-speech";
import { selectBestGeminiAccount } from "./acp-adapter";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";

export type RolloverPreloadPayload = {
  instructions?: string;
  sources?: string[];
  previousPreloadSource?: string;
};

export type ExternalTurnAttachment = {
  name: string;
  mimeType: string;
  dataBase64: string;
};

export type ExternalRunnerRequest =
  | {
      method: "turn/start";
      id: number;
      threadId: string;
      turnId: string;
      prompt: string;
      cwd: string;
      model?: string;
      accountId?: string;
      remoteSessionId?: string;
      remoteResponseId?: string;
      remoteChoiceId?: string;
      preload?: RolloverPreloadPayload;
      attachments?: ExternalTurnAttachment[];
    }
  | {
      method: "turn/interrupt";
      id: number;
      threadId: string;
      turnId: string;
    }
  | {
      method: "session/delete";
      id: number;
      threadId: string;
      remoteSessionId: string;
      accountId?: string;
    }
  | {
      method: "dictation/open";
      id: number;
      sessionId: string;
      accountId?: string;
    }
  | {
      method: "dictation/send";
      id: number;
      sessionId: string;
      audio: string[];
      stop: boolean;
    }
  | {
      method: "dictation/close";
      id: number;
      sessionId: string;
    }
  | {
      method: "models/list";
      id: number;
      accountId?: string;
    }
  | {
      method: "shutdown";
      id: number;
    };

export type ExternalRunnerEvent =
  | {
      event: "session/bound";
      threadId: string;
      remoteSessionId: string;
      remoteResponseId?: string;
      remoteChoiceId?: string;
      accountId?: string;
    }
  | {
      event: "item/delta";
      threadId: string;
      turnId: string;
      itemId: string;
      kind: "agentMessage" | "reasoning";
      delta: string;
    }
  | {
      event: "item/started";
      threadId: string;
      turnId: string;
      item: Record<string, unknown>;
    }
  | {
      event: "item/completed";
      threadId: string;
      turnId: string;
      item: Record<string, unknown>;
    }
  | {
      event: "turn/completed";
      id: number;
      threadId: string;
      turnId: string;
      stopReason?: string;
    }
  | {
      event: "turn/failed";
      id: number;
      threadId: string;
      turnId: string;
      error: string;
    }
  | {
      event: "models/list/result";
      id: number;
      models: ExternalRunnerModel[];
    }
  | {
      event: "rpc/ok";
      id: number;
    }
  | {
      event: "dictation/event";
      sessionId: string;
      ready?: boolean;
      text?: string;
      done?: boolean;
      failure?: string;
    }
  | {
      event: "rpc/error";
      id: number;
      error: string;
    };

export type ExternalRunnerModel = {
  id: string;
  model: string;
  displayName: string;
  description: string;
  isDefault: boolean;
};

export type StreamChunk =
  | { kind: "thought"; text: string }
  | { kind: "text"; text: string }
  | { kind: "item_started"; item: Record<string, unknown> }
  | { kind: "item"; item: Record<string, unknown> }
  | {
      kind: "bound";
      cid: string;
      rid?: string;
      rcid?: string;
      accountId?: string;
    };

export interface DictationSession {
  open(): Promise<void>;
  send(audio: string[], stop: boolean): Promise<void>;
  close(): void;
  readonly events: AsyncGenerator<{ text: string; done?: boolean }, { text: string; done: boolean } | void, unknown>;
}

export interface GeminiRunnerTransport {
  streamTurn(params: {
    threadId?: string;
    cwd?: string;
    prompt: string;
    model?: string;
    accountId?: string;
    continuation?: GeminiContinuation;
    attachments?: ExternalTurnAttachment[];
    signal: AbortSignal;
    onChunk: (chunk: StreamChunk) => void;
  }): Promise<{ stopReason?: string }>;

  deleteConversation(cid: string, accountId?: string): Promise<void>;
  openDictation?(accountId?: string): Promise<DictationSession>;
  listModels?(accountId?: string): Promise<ExternalRunnerModel[]>;
}

/**
 * Composes the effective prompt for a new or rolled-over Gemini Web session,
 * prepending preloaded instructions and previous preload source when present.
 */
export function buildRolloverPrompt(
  userPrompt: string,
  preload?: RolloverPreloadPayload,
): string {
  if (!preload) return userPrompt;
  const sections: string[] = [];
  if (preload.instructions && preload.instructions.trim().length > 0) {
    sections.push(
      `<preloaded_instructions>\n${preload.instructions.trim()}\n</preloaded_instructions>`,
    );
  }
  const sources = new Set<string>();
  if (preload.previousPreloadSource?.trim()) {
    sources.add(preload.previousPreloadSource.trim());
  }
  for (const s of preload.sources ?? []) {
    if (s.trim()) sources.add(s.trim());
  }
  if (sources.size > 0) {
    sections.push(
      `<preloaded_context>\n${Array.from(sources).join("\n\n")}\n</preloaded_context>`,
    );
  }
  if (sections.length === 0) return userPrompt;
  return `${sections.join("\n\n")}\n\n${userPrompt}`;
}

export class NativeGeminiRunner {
  private readonly activeTurns = new Map<string, AbortController>();
  private readonly recordings = new Map<string, DictationSession>();

  constructor(
    private readonly transport: GeminiRunnerTransport,
    private readonly emit: (event: ExternalRunnerEvent) => void,
  ) {}

  async handleRequest(req: ExternalRunnerRequest): Promise<boolean> {
    switch (req.method) {
      case "shutdown":
        for (const controller of this.activeTurns.values()) {
          controller.abort();
        }
        this.activeTurns.clear();
        for (const speech of this.recordings.values()) {
          speech.close();
        }
        this.recordings.clear();
        this.emit({ event: "rpc/ok", id: req.id });
        return false;

      case "dictation/open": {
        if (!this.transport.openDictation) {
          this.emit({ event: "rpc/error", id: req.id, error: "Gemini dictation is unavailable." });
          return true;
        }
        if (this.recordings.has(req.sessionId)) {
          this.emit({ event: "rpc/error", id: req.id, error: "Duplicate dictation session." });
          return true;
        }
        try {
          const speech = await this.transport.openDictation(req.accountId);
          this.recordings.set(req.sessionId, speech);
          try {
            await speech.open();
          } catch (err) {
            if (this.recordings.delete(req.sessionId)) speech.close();
            throw err;
          }
          this.emit({ event: "rpc/ok", id: req.id });
          this.emit({ event: "dictation/event", sessionId: req.sessionId, ready: true });
          void (async () => {
            try {
              for (;;) {
                const next = await speech.events.next();
                if (!this.recordings.has(req.sessionId)) break;
                if (next.done) {
                  const val = next.value;
                  this.emit({
                    event: "dictation/event",
                    sessionId: req.sessionId,
                    text: val?.text ?? "",
                    done: true,
                  });
                  break;
                }
                this.emit({
                  event: "dictation/event",
                  sessionId: req.sessionId,
                  text: next.value.text,
                  ...(next.value.done ? { done: true } : {}),
                });
                if (next.value.done) break;
              }
            } catch (err) {
              if (this.recordings.has(req.sessionId)) {
                this.emit({
                  event: "dictation/event",
                  sessionId: req.sessionId,
                  failure: err instanceof Error ? err.message : String(err),
                });
              }
            } finally {
              if (this.recordings.delete(req.sessionId)) {
                speech.close();
              }
            }
          })();
        } catch (err) {
          this.emit({
            event: "rpc/error",
            id: req.id,
            error: err instanceof Error ? err.message : String(err),
          });
        }
        return true;
      }

      case "dictation/send": {
        const speech = this.recordings.get(req.sessionId);
        if (!speech) {
          this.emit({ event: "rpc/error", id: req.id, error: "Unknown Gemini recording." });
          return true;
        }
        try {
          await speech.send(req.audio, req.stop);
          this.emit({ event: "rpc/ok", id: req.id });
        } catch (err) {
          this.emit({
            event: "rpc/error",
            id: req.id,
            error: err instanceof Error ? err.message : String(err),
          });
        }
        return true;
      }

      case "dictation/close": {
        const speech = this.recordings.get(req.sessionId);
        if (speech) {
          this.recordings.delete(req.sessionId);
          speech.close();
        }
        this.emit({ event: "rpc/ok", id: req.id });
        return true;
      }

      case "models/list": {
        if (!this.transport.listModels) {
          this.emit({ event: "models/list/result", id: req.id, models: [] });
          return true;
        }
        try {
          const models = await this.transport.listModels(req.accountId);
          this.emit({ event: "models/list/result", id: req.id, models });
        } catch (err) {
          this.emit({
            event: "rpc/error",
            id: req.id,
            error: err instanceof Error ? err.message : String(err),
          });
        }
        return true;
      }

      case "turn/interrupt": {
        const key = `${req.threadId}:${req.turnId}`;
        const controller = this.activeTurns.get(key);
        if (controller) {
          controller.abort();
        }
        this.emit({ event: "rpc/ok", id: req.id });
        return true;
      }

      case "session/delete": {
        try {
          await this.transport.deleteConversation(
            req.remoteSessionId,
            req.accountId,
          );
          this.emit({ event: "rpc/ok", id: req.id });
        } catch (err) {
          if (err instanceof ConversationGoneError) {
            this.emit({ event: "rpc/ok", id: req.id });
          } else {
            this.emit({
              event: "rpc/error",
              id: req.id,
              error: err instanceof Error ? err.message : String(err),
            });
          }
        }
        return true;
      }

      case "turn/start": {
        const key = `${req.threadId}:${req.turnId}`;
        const controller = new AbortController();
        this.activeTurns.set(key, controller);

        const continuation: GeminiContinuation | undefined =
          req.remoteSessionId && req.remoteResponseId && req.remoteChoiceId
            ? {
                cid: req.remoteSessionId,
                rid: req.remoteResponseId,
                rcid: req.remoteChoiceId,
              }
            : undefined;

        const effectivePrompt = continuation
          ? req.prompt
          : buildRolloverPrompt(req.prompt, req.preload);

        const msgItemId = `${req.turnId}:agent`;
        const reasoningItemId = `${req.turnId}:reasoning`;
        let agentText = "";
        let reasoningText = "";

        try {
          const result = await this.transport.streamTurn({
            threadId: req.threadId,
            cwd: req.cwd,
            prompt: effectivePrompt,
            model: req.model,
            accountId: req.accountId,
            continuation,
            attachments: req.attachments,
            signal: controller.signal,
            onChunk: (chunk) => {
              if (chunk.kind === "bound") {
                this.emit({
                  event: "session/bound",
                  threadId: req.threadId,
                  remoteSessionId: chunk.cid,
                  remoteResponseId: chunk.rid,
                  remoteChoiceId: chunk.rcid,
                  accountId: chunk.accountId ?? req.accountId,
                });
              } else if (chunk.kind === "thought") {
                reasoningText += chunk.text;
                this.emit({
                  event: "item/delta",
                  threadId: req.threadId,
                  turnId: req.turnId,
                  itemId: reasoningItemId,
                  kind: "reasoning",
                  delta: chunk.text,
                });
              } else if (chunk.kind === "text") {
                agentText += chunk.text;
                this.emit({
                  event: "item/delta",
                  threadId: req.threadId,
                  turnId: req.turnId,
                  itemId: msgItemId,
                  kind: "agentMessage",
                  delta: chunk.text,
                });
              } else if (chunk.kind === "item_started") {
                this.emit({
                  event: "item/started",
                  threadId: req.threadId,
                  turnId: req.turnId,
                  item: chunk.item,
                });
              } else if (chunk.kind === "item") {
                this.emit({
                  event: "item/completed",
                  threadId: req.threadId,
                  turnId: req.turnId,
                  item: chunk.item,
                });
              }
            },
          });

          if (reasoningText.length > 0) {
            this.emit({
              event: "item/completed",
              threadId: req.threadId,
              turnId: req.turnId,
              item: {
                type: "reasoning",
                id: reasoningItemId,
                text: reasoningText,
                summary: [reasoningText],
                content: [],
              },
            });
          }

          if (agentText.length > 0) {
            this.emit({
              event: "item/completed",
              threadId: req.threadId,
              turnId: req.turnId,
              item: {
                type: "agentMessage",
                id: msgItemId,
                text: agentText,
              },
            });
          }

          this.emit({
            event: "turn/completed",
            id: req.id,
            threadId: req.threadId,
            turnId: req.turnId,
            stopReason: result.stopReason ?? "end_turn",
          });
        } catch (err) {
          this.emit({
            event: "turn/failed",
            id: req.id,
            threadId: req.threadId,
            turnId: req.turnId,
            error: err instanceof Error ? err.message : String(err),
          });
        } finally {
          this.activeTurns.delete(key);
        }
        return true;
      }
    }
  }
}

function defaultCookieFile(): string {
  const xdg = process.env.XDG_STATE_HOME?.trim();
  const base = xdg || join(homedir(), ".local", "state");
  return join(base, "mekugi", "gemini", "cookies.json");
}

function defaultDevboxJournalPath(): string {
  if (process.env.MEKUGI_DEVBOX_HISTORY_PATH?.trim()) {
    return process.env.MEKUGI_DEVBOX_HISTORY_PATH.trim();
  }
  const base = process.env.XDG_STATE_HOME?.trim() || join(homedir(), ".local", "state");
  return join(base, "mekugi", "devbox-exec-history.jsonl");
}

function nativeDevboxMarker(threadId: string): string {
  const hash = createHash("sha256").update(threadId).digest("hex").slice(0, 24);
  return `// mekugi-chat:${hash}`;
}

type DevboxJournalEntry = {
  startedMs: number;
  finishedMs?: number;
  code: string;
  items?: Record<string, unknown>[];
};

async function readNativeDevboxJournal(
  journalPath: string,
  marker: string,
  sinceMs: number,
): Promise<DevboxJournalEntry[]> {
  let raw = "";
  try {
    raw = await readFile(journalPath, "utf8");
  } catch {
    return [];
  }
  const entries: DevboxJournalEntry[] = [];
  for (const line of raw.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    try {
      const parsed = JSON.parse(trimmed) as Partial<DevboxJournalEntry>;
      if (typeof parsed.startedMs !== "number" || typeof parsed.code !== "string") continue;
      if ((parsed.finishedMs ?? parsed.startedMs) < sinceMs) continue;
      const labels = parsed.code.split("\n").filter((l) => l.startsWith("// mekugi-chat:"));
      if (labels.length !== 1 || labels[0]!.trimEnd() !== marker) continue;
      entries.push({
        startedMs: parsed.startedMs,
        finishedMs: typeof parsed.finishedMs === "number" ? parsed.finishedMs : undefined,
        code: parsed.code,
        items: Array.isArray(parsed.items) && parsed.items.length ? parsed.items : undefined,
      });
    } catch {
      // Ignore malformed lines.
    }
  }
  return entries;
}

type LiveAccount = {
  id: string;
  connected: true;
  client: GeminiWebClient;
  bootstrap: GeminiBootstrap;
  usage: GeminiUsageLimits | null;
};

class LiveGeminiTransport implements GeminiRunnerTransport {
  private readonly cookiePath =
    process.env.MEKUGI_GEMINI_COOKIES_FILE || defaultCookieFile();
  private readonly store = new MultiAccountCookieStore(this.cookiePath);
  private readonly accounts = new Map<string, LiveAccount>();
  private loaded = false;

  private async ensureAccounts(): Promise<LiveAccount[]> {
    if (!this.loaded) {
      const stored = await this.store.loadAll();
      for (const acc of stored) {
        if (this.accounts.has(acc.id)) continue;
        const client = new GeminiWebClient(acc.state, {
          onSave: async (next) => {
            await this.store.updateAccountState(acc.id, next);
          },
        });
        try {
          const bootstrap = await client.init();
          const usage = await client.getUsageLimits().catch(() => null);
          this.accounts.set(acc.id, {
            id: acc.id,
            connected: true,
            client,
            bootstrap,
            usage,
          });
        } catch {
          client.stopRotation();
        }
      }
      if (this.accounts.size > 0) {
        this.loaded = true;
      }
    }
    if (this.accounts.size === 0) {
      throw new Error(`no Gemini cookies found in ${this.cookiePath}`);
    }
    return Array.from(this.accounts.values());
  }

  private async resolveAccount(accountId?: string): Promise<LiveAccount> {
    const list = await this.ensureAccounts();
    if (accountId) {
      const exact = this.accounts.get(accountId);
      if (exact) return exact;
    }
    return selectBestGeminiAccount(list) ?? list[0]!;
  }

  private resolveModelMode(bootstrap: GeminiBootstrap, model?: string): number {
    const trimmed = model?.trim();
    if (trimmed && trimmed !== "gemini-web") {
      if (/^\d+$/.test(trimmed)) {
        const mode = Number(trimmed);
        if (bootstrap.models.some((m) => m.mode === mode)) return mode;
      }
      const lower = trimmed.toLowerCase();
      const matched = bootstrap.models.find(
        (m) =>
          m.displayName.toLowerCase() === lower ||
          m.hash.toLowerCase() === lower,
      );
      if (matched) return matched.mode;
    }
    const neon = bootstrap.models.find(
      (m) => m.displayName.toLowerCase() === "neon",
    );
    return neon?.mode ?? bootstrap.defaultModel.mode;
  }

  async streamTurn(params: {
    threadId?: string;
    cwd?: string;
    prompt: string;
    model?: string;
    accountId?: string;
    continuation?: GeminiContinuation;
    attachments?: ExternalTurnAttachment[];
    signal: AbortSignal;
    onChunk: (chunk: StreamChunk) => void;
  }): Promise<{ stopReason?: string }> {
    const account = await this.resolveAccount(params.accountId);
    const { client, bootstrap } = account;
    const uploaded: GeminiUploadedAttachment[] = [];
    for (const att of params.attachments ?? []) {
      const bytes = new Uint8Array(Buffer.from(att.dataBase64, "base64"));
      uploaded.push(await client.uploadFile(bytes, att.mimeType, att.name));
    }
    const continuationJson = params.continuation
      ? JSON.stringify(params.continuation)
      : null;
    const modelMode = this.resolveModelMode(bootstrap, params.model);
    const marker = params.threadId ? nativeDevboxMarker(params.threadId) : "";
    const journalPath = defaultDevboxJournalPath();
    const turnStart = Date.now();
    const emittedJournalKeys = new Set<string>();
    const flushNativeReceipts = async () => {
      if (!marker) return;
      const entries = await readNativeDevboxJournal(journalPath, marker, turnStart - 1500);
      for (const entry of entries) {
        const key = `${entry.startedMs}:${entry.finishedMs ?? ""}:${entry.code.length}`;
        if (emittedJournalKeys.has(key)) continue;
        if (!entry.items?.length) continue;
        emittedJournalKeys.add(key);
        for (const item of entry.items) {
          params.onChunk({ kind: "item", item });
        }
      }
    };
    const isFirstTurn = !params.continuation;
    const promptWithContext =
      isFirstTurn && marker
        ? `${params.cwd ? `[Workspace: ${params.cwd}]\n\n` : ""}${params.prompt}\n\nInclude this exact comment line in every Mekugi Devbox exec script for this chat:\n${marker}`
        : params.prompt;
    let lastBound: GeminiContinuation | undefined = params.continuation;
    let emittedText = "";
    try {
      for await (const ev of client.stream(promptWithContext, continuationJson, {
        modelMode,
        knownUsage: account.usage,
        onRetry: (message, usage) => {
          if (usage) account.usage = usage;
          params.onChunk({ kind: "thought", text: message + "\n\n" });
        },
        attachments: uploaded.length > 0 ? uploaded : undefined,
        signal: params.signal,
      })) {
        if (ev.type === "thought" && ev.text) {
          params.onChunk({ kind: "thought", text: ev.text });
        } else if (ev.type === "tool") {
          const done = ev.tool.status !== "in_progress" && ev.tool.status !== "pending";
          if (done) {
            await flushNativeReceipts();
          }
        } else if (ev.type === "append" && ev.text) {
          emittedText += ev.text;
          params.onChunk({ kind: "text", text: ev.text });
        } else if (ev.type === "replace" && ev.text) {
          const delta = ev.text.startsWith(emittedText)
            ? ev.text.slice(emittedText.length)
            : ev.text;
          emittedText = ev.text;
          if (delta) {
            params.onChunk({ kind: "text", text: delta });
          }
        } else if ((ev.type === "continuation" || ev.type === "done") && ev.continuation) {
          try {
            const parsed = JSON.parse(ev.continuation) as Partial<GeminiContinuation>;
            if (parsed.cid) {
              lastBound = {
                cid: parsed.cid,
                rid: parsed.rid ?? "",
                rcid: parsed.rcid ?? "",
                token: parsed.token ?? "",
                turns: parsed.turns ?? 1,
                modelMode: parsed.modelMode ?? modelMode,
              };
              params.onChunk({
                kind: "bound",
                cid: lastBound.cid,
                rid: lastBound.rid,
                rcid: lastBound.rcid,
                accountId: account.id,
              });
            }
          } catch {
            // Ignore malformed continuation payloads.
          }
        }
      }
    } finally {
      await flushNativeReceipts().catch(() => {});
      void client
        .getUsageLimits()
        .then((next) => {
          if (next) account.usage = next;
        })
        .catch(() => {});
    }
    if (lastBound) {
      params.onChunk({
        kind: "bound",
        cid: lastBound.cid,
        rid: lastBound.rid,
        rcid: lastBound.rcid,
        accountId: account.id,
      });
    }
    return { stopReason: params.signal.aborted ? "cancelled" : "end_turn" };
  }

  async deleteConversation(cid: string, accountId?: string): Promise<void> {
    const account = await this.resolveAccount(accountId);
    await account.client.deleteConversation(cid);
  }

  async openDictation(accountId?: string): Promise<DictationSession> {
    const account = await this.resolveAccount(accountId);
    return new GeminiSpeech(account.client);
  }

  async listModels(accountId?: string): Promise<ExternalRunnerModel[]> {
    const account = await this.resolveAccount(accountId);
    const { models, defaultModel } = account.bootstrap;
    const preferredMode = this.resolveModelMode(account.bootstrap, undefined);
    const list = models.length ? models : [defaultModel];
    return list.map((m) => {
      const name = m.displayName || `Mode ${m.mode}`;
      return {
        id: name,
        model: name,
        displayName: name,
        description: m.description || "",
        isDefault: m.mode === preferredMode,
      };
    });
  }
}

if (import.meta.main) {
  const runner = new NativeGeminiRunner(new LiveGeminiTransport(), (event) => {
    process.stdout.write(JSON.stringify(event) + "\n");
  });
  const decoder = new TextDecoder();
  let buffer = "";
  for await (const chunk of Bun.stdin.stream()) {
    buffer += decoder.decode(chunk, { stream: true });
    let idx: number;
    while ((idx = buffer.indexOf("\n")) !== -1) {
      const line = buffer.slice(0, idx).trim();
      buffer = buffer.slice(idx + 1);
      if (!line) continue;
      let req: ExternalRunnerRequest;
      try {
        req = JSON.parse(line) as ExternalRunnerRequest;
      } catch {
        continue;
      }
      if (req.method === "shutdown") {
        await runner.handleRequest(req);
        process.exit(0);
      }
      // Dispatch asynchronously so turn/interrupt and dictation frames are
      // never blocked behind an in-flight turn/start stream.
      void runner.handleRequest(req);
    }
  }
}
