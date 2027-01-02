import type { ResponseItem } from "../../codex-rs/app-server-protocol/schema/typescript/ResponseItem";
import {
  AUTO_CONTINUE_PROMPT,
  GeminiUpstreamError,
  GeminiWebClient,
  isAutoContinueTailPrefix,
  stripAutoContinueMarker,
  type GeminiConversationMode,
  type GeminiThinkingLevel,
  type GeminiUploadedAttachment,
  type MediaTarget,
  type ProviderConfirmation,
  type ToolActivityTracker,
} from "./gemini-web";

export type StreamRequest = {
  op: "stream";
  accountId: string;
  model: string;
  mode?: GeminiConversationMode;
  effort?: GeminiThinkingLevel | null;
  cursor: string | null;
  input: ResponseItem[];
  files: [string, string][];
  media: MediaTarget;
};

export type Frame =
  | { type: "ready" | "done" }
  | { type: "cursor"; cursor: string }
  | { type: "text" | "thought"; text: string }
  | { type: "revision"; previous: string; text: string }
  | { type: "notice"; message: string }
  | { type: "confirm"; title: string; options: string[] };

// WebChannel has one string field and one upload list. Native input already
// contains the complete ordered text, including any context frames.
async function encode(client: GeminiWebClient, request: StreamRequest, signal: AbortSignal) {
  const text: string[] = [];
  const attachments: GeminiUploadedAttachment[] = [];
  const upload = async (url: string, name?: string) => {
    signal.throwIfAborted();
    const match = /^data:([^;,]+)(?:;[^,]*)?;base64,/.exec(url);
    if (!match) throw new Error("Expected inline data for a Gemini upload.");
    const bytes = Buffer.from(url.slice(match[0].length), "base64");
    const mime = match[1]!;
    const filename = name || mime.replace("/", "-" + (attachments.length + 1) + ".");
    attachments.push(await client.uploadFile(bytes, mime, filename, signal));
  };
  for (const item of request.input) {
    if (item.type === "agent_message") {
      const formatted = formatAgentMessage(item);
      if (formatted) text.push(formatted);
      continue;
    }
    const parts = item.type === "message" ? item.content
      : item.type === "function_call_output" ? item.output : [];
    if (typeof parts === "string") {
      text.push(parts);
      continue;
    }
    for (const part of parts) {
      if ("text" in part) text.push(part.text);
      else if ("image_url" in part) await upload(part.image_url);
      else if ("audio_url" in part) await upload(part.audio_url);
      else throw new Error("Gemini cannot access a hosted file reference.");
    }
  }
  for (const [name, url] of request.files) await upload(url, name);
  // A native retry after mid-turn tool calls or auto-continue only carries the
  // fresh Devbox receipt because prior items are already sampled.
  if (
    request.cursor &&
    attachments.length === 0 &&
    text.every((part) => DEVBOX_CONTEXT_RE.test(part))
  ) {
    text.push(AUTO_CONTINUE_PROMPT);
  }
  return { prompt: text.join("\n\n"), attachments };
}

function formatAgentMessage(
  item: Extract<ResponseItem, { type: "agent_message" }>,
): string | null {
  const parts: string[] = [];
  for (const part of item.content) {
    if (part.type === "input_text" && part.text.length > 0) {
      parts.push(part.text);
    }
  }
  if (parts.length === 0) return null;
  const body = parts.join("\n\n");
  const header =
    item.author && item.recipient
      ? `Agent message from ${item.author} to ${item.recipient}:`
      : item.author
        ? `Agent message from ${item.author}:`
        : item.recipient
          ? `Agent message to ${item.recipient}:`
          : "Agent message:";
  return `${header}\n${body}`;
}

const DEVBOX_CONTEXT_RE =
  /^\s*<codex_internal_context\s+source="devbox">\s*([\s\S]*?)\s*<\/codex_internal_context>\s*$/;

// Auto-continue stays inside the same native turn, so keep the active Devbox
// receipt/ticket without replaying turn-start cells or processes that may now
// be stale.
function autoContinuePrompt(input: ResponseItem[]): string {
  let body: string | null = null;
  for (const item of input) {
    if (item.type !== "message") continue;
    for (const part of item.content) {
      if (!("text" in part)) continue;
      const match = DEVBOX_CONTEXT_RE.exec(part.text);
      if (match) body = match[1]!;
    }
  }
  if (!body) return AUTO_CONTINUE_PROMPT;
  const kept: string[] = [];
  for (const raw of body.split(/\r?\n/)) {
    const line = raw.trimEnd();
    if (line.startsWith("Active cells:") || line.startsWith("Active processes:")) break;
    if (line.length > 0) kept.push(line);
  }
  if (kept.length === 0) return AUTO_CONTINUE_PROMPT;
  return `<codex_internal_context source="devbox">\n${kept.join("\n")}\n</codex_internal_context>\n\n${AUTO_CONTINUE_PROMPT}`;
}

// Hide only a possible trailing control line, not a marker quoted in prose.
function visiblePrefix(text: string) {
  const last = text.trimEnd();
  const line = last.lastIndexOf("\n") + 1;
  return (isAutoContinueTailPrefix(last.slice(line)) ? last.slice(0, line) : last).trimEnd();
}

export async function stream(
  client: GeminiWebClient,
  request: StreamRequest,
  signal: AbortSignal,
  send: (frame: Frame) => void,
  confirm: (frame: Extract<Frame, { type: "confirm" }>) => Promise<number | null>,
  acceptedTool: () => boolean,
  toolActivity?: ToolActivityTracker,
  timing?: { readIdleMs?: number; noProgressMs?: number },
) {
  let { prompt, attachments } = await encode(client, request, signal);
  const continuePrompt = autoContinuePrompt(request.input);
  const hasDevboxContext = continuePrompt !== AUTO_CONTINUE_PROMPT;
  let cursor = request.cursor;
  let continues = 0;
  const maxContinues = request.mode === "chat" ? 10 : 3;
  let confirmations = 0;
  let emitted = false;
  for (;;) {
    let confirmation: ProviderConfirmation | undefined;
    let answer = "";
    let visible = "";
    let usedTools = false;
    let finished = false;
    const publish = (next: string, final = false) => {
      if (next === visible) return;
      if (!next.startsWith(visible)) {
        // Native deltas are append-only. Let item completion replace the
        // provisional text instead of appending the revised answer twice.
        if (final) send({ type: "revision", previous: visible, text: next });
        return;
      }
      const delta = next.slice(visible.length);
      send({ type: "text", text: !visible && emitted ? "\n\n" + delta : delta });
      emitted = true;
      visible = next;
    };
    for await (const event of client.stream(prompt, cursor, {
      modelMode: Number(request.model),
      conversationMode: request.mode,
      thinkingLevel: request.effort ?? undefined,
      attachments,
      signal,
      toolStarted: acceptedTool,
      toolActivity,
      readIdleMs: timing?.readIdleMs,
      noProgressMs: timing?.noProgressMs,
      media: request.media,
      onRetry: (message) => send({ type: "notice", message }),
    })) {
      signal.throwIfAborted();
      switch (event.type) {
        case "ready": send({ type: "ready" }); break;
        case "tool": usedTools = true; break;
        case "cursor":
        case "done":
          finished = event.type === "done";
          if (cursor !== event.cursor) send({ type: "cursor", cursor: event.cursor });
          cursor = event.cursor;
          break;
        case "confirmation": confirmation = event.confirmation; break;
        case "thought": send({ type: "thought", text: event.text }); break;
        case "answer":
          answer = event.text;
          publish(visiblePrefix(answer));
          break;
      }
    }
    signal.throwIfAborted();
    if (!finished) throw new GeminiUpstreamError("Gemini Web stream ended early.");
    const canAutoContinue =
      usedTools || continues > 0 || (request.mode === "chat" && hasDevboxContext);
    const tail = canAutoContinue
      ? stripAutoContinueMarker(answer)
      : { text: answer, continued: false };
    publish(tail.text, true);
    attachments = [];
    if (confirmation) {
      if (++confirmations > 8) throw new Error("Too many Gemini confirmations.");
      const { title, appName, details, options } = confirmation;
      const choice = await confirm({
        type: "confirm",
        title: [appName, title, details].filter(Boolean).join("\n\n"),
        options: options.map((option) => option.label),
      });
      const selected = choice ? options[choice - 1] : options.find((o) => o.kind === "reject_once");
      if (!selected) throw new Error("Gemini action was not confirmed.");
      prompt = selected.replyText;
    } else if (tail.continued && continues++ < maxContinues) {
      prompt = continuePrompt;
    } else {
      send({ type: "done" });
      return;
    }
  }
}
