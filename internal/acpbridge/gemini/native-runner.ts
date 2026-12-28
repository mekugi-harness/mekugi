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
  type GeminiContinuation,
  type GeminiUploadedAttachment,
} from "./gemini-web";
import { MultiAccountCookieStore } from "./gemini-cookies";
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
      event: "rpc/ok";
      id: number;
    }
  | {
      event: "rpc/error";
      id: number;
      error: string;
    };

export type StreamChunk =
  | { kind: "thought"; text: string }
  | { kind: "text"; text: string }
  | { kind: "item"; item: Record<string, unknown> }
  | {
      kind: "bound";
      cid: string;
      rid?: string;
      rcid?: string;
      accountId?: string;
    };

export interface GeminiRunnerTransport {
  streamTurn(params: {
    prompt: string;
    model?: string;
    accountId?: string;
    continuation?: GeminiContinuation;
    attachments?: ExternalTurnAttachment[];
    signal: AbortSignal;
    onChunk: (chunk: StreamChunk) => void;
  }): Promise<{ stopReason?: string }>;

  deleteConversation(cid: string, accountId?: string): Promise<void>;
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
        this.emit({ event: "rpc/ok", id: req.id });
        return false;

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

class LiveGeminiTransport implements GeminiRunnerTransport {
  private client: GeminiWebClient | null = null;

  private async ensureClient(accountId?: string): Promise<GeminiWebClient> {
    if (this.client) return this.client;
    const cookiePath =
      process.env.MEKUGI_GEMINI_COOKIES_FILE ||
      join(homedir(), ".mekugi", "gemini-cookies.json");
    const store = new MultiAccountCookieStore(cookiePath);
    const data = await store.load();
    const account =
      (accountId ? data.accounts.find((a) => a.id === accountId) : undefined) ??
      data.accounts[0];
    if (!account) {
      throw new Error(`no Gemini cookies found in ${cookiePath}`);
    }
    const client = new GeminiWebClient(account.cookies, {
      onSave: async (next) => {
        await store.saveAccount(account.id, next);
      },
    });
    await client.init();
    this.client = client;
    return client;
  }

  async streamTurn(params: {
    prompt: string;
    model?: string;
    accountId?: string;
    continuation?: GeminiContinuation;
    attachments?: ExternalTurnAttachment[];
    signal: AbortSignal;
    onChunk: (chunk: StreamChunk) => void;
  }): Promise<{ stopReason?: string }> {
    const client = await this.ensureClient(params.accountId);
    const uploaded: GeminiUploadedAttachment[] = [];
    for (const att of params.attachments ?? []) {
      const bytes = new Uint8Array(Buffer.from(att.dataBase64, "base64"));
      uploaded.push(await client.uploadFile(bytes, att.mimeType, att.name));
    }
    const continuationJson = params.continuation
      ? JSON.stringify(params.continuation)
      : null;
    let lastBound: GeminiContinuation | undefined = params.continuation;
    let emittedText = "";
    for await (const ev of client.stream(params.prompt, continuationJson, {
      attachments: uploaded.length > 0 ? uploaded : undefined,
      signal: params.signal,
    })) {
      if (ev.type === "thought" && ev.text) {
        params.onChunk({ kind: "thought", text: ev.text });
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
              modelMode: parsed.modelMode ?? 0,
            };
            params.onChunk({
              kind: "bound",
              cid: lastBound.cid,
              rid: lastBound.rid,
              rcid: lastBound.rcid,
              accountId: params.accountId,
            });
          }
        } catch {
          // Ignore malformed continuation payloads.
        }
      }
    }
    if (lastBound) {
      params.onChunk({
        kind: "bound",
        cid: lastBound.cid,
        rid: lastBound.rid,
        rcid: lastBound.rcid,
        accountId: params.accountId,
      });
    }
    return { stopReason: params.signal.aborted ? "cancelled" : "end_turn" };
  }

  async deleteConversation(cid: string, accountId?: string): Promise<void> {
    const client = await this.ensureClient(accountId);
    await client.deleteConversation(cid);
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
      const keepRunning = await runner.handleRequest(req);
      if (!keepRunning) {
        process.exit(0);
      }
    }
  }
}
