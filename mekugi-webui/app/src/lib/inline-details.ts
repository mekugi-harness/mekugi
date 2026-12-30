import { detailRange, type LineRange } from "./detail-link";
import type { ContentResourceResponse, Entry, ThreadItem } from "./protocol";
import { mcpToolEnvelope } from "./stream.svelte";

export const runPreviews = Symbol("run previews");
export type RunSource = Pick<import("./stream.svelte").Stream, "readContent">;

export const INLINE_DETAIL_MAX_LINES = 20;
export const INLINE_DETAIL_MAX_CHARS = 1600;
const INLINE_DETAIL_MAX_SOURCES = 5;

function textMetrics(text: string): { lines: number; chars: number } {
  if (!text) return { lines: 0, chars: 0 };
  const trimmed = text.replace(/\n$/, "");
  if (!trimmed) return { lines: 0, chars: 0 };
  return {
    lines: trimmed.split("\n").length,
    chars: trimmed.length,
  };
}

export function isShortDetailText(text: string): boolean {
  const { lines, chars } = textMetrics(text);
  return lines <= INLINE_DETAIL_MAX_LINES && chars <= INLINE_DETAIL_MAX_CHARS;
}

function fitsCommand(item: Extract<ThreadItem, { type: "commandExecution" }>, text: string) {
  const script = textMetrics(item.display?.script ?? item.command);
  const output = textMetrics(text);
  return (
    script.lines + output.lines <= INLINE_DETAIL_MAX_LINES &&
    script.chars + output.chars <= INLINE_DETAIL_MAX_CHARS
  );
}

// Measure only what the citation would quote. Never fall back to the
// entire output when the requested lines are missing or were omitted.
export function runExcerpt(response: ContentResourceResponse | undefined, range?: LineRange) {
  // Older servers can return an ordinary detail item without review status.
  if (response?.runPreview !== true) return;
  const item = response.item;
  if (item?.type !== "commandExecution" || !item.aggregatedOutput) return;
  if (item.status !== "completed" && item.status !== "failed") return;
  const text = range
    ? detailRange(item.aggregatedOutput, range, true)?.marked
    : item.aggregatedOutput;
  if (text?.trim() && fitsCommand(item, text)) return text;
}

// Fast synchronous check before fetching full item content. Returns true when
// the entry is definitely unsuitable for inline expansion and should open the
// Details pane immediately.
export function mustOpenDetailsPane(entry: Entry): boolean {
  if (entry.kind === "user" || entry.retainedFileChange) return true;
  if ((entry.sourceReceipts?.length ?? 0) > INLINE_DETAIL_MAX_SOURCES) return true;
  for (const value of entry.values ?? []) {
    const tailCount = (value.tail?.length ?? 0) + (value.tailOmitted ?? 0);
    if (tailCount > INLINE_DETAIL_MAX_LINES) return true;
    if ((value.codeLines ?? 0) > INLINE_DETAIL_MAX_LINES) return true;
    if (value.code && !isShortDetailText(value.code)) return true;
    if (value.body && !isShortDetailText(value.body)) return true;
  }
  return false;
}

// Decides whether resolved detail content is concise enough to expand inline
// beneath the row (like thoughts) rather than opening the Details side pane.
export function fitsInlineDetails(entry: Entry, item?: ThreadItem): boolean {
  if (entry.kind === "user" || entry.retainedFileChange) return false;
  if (!item) {
    if (entry.sourceReceipts?.length) {
      return entry.sourceReceipts.length <= INLINE_DETAIL_MAX_SOURCES;
    }
    const body = entry.values?.[0]?.body ?? entry.text ?? "";
    return isShortDetailText(body);
  }
  switch (item.type) {
    case "fileChange":
    case "userMessage":
      return false;
    case "commandExecution":
      return fitsCommand(item, item.aggregatedOutput ?? "");
    case "mcpToolCall":
      return isShortDetailText(mcpToolEnvelope(item));
    case "contextResetOutcome":
      return isShortDetailText(item.diagnostic ?? "");
    case "contextCompaction":
      return (
        isShortDetailText(item.summary ?? "") &&
        (item.sourceAcquisition?.sources.length ?? 0) <= INLINE_DETAIL_MAX_SOURCES
      );
    case "functionCallOutput": {
      const sources = item.sourceReceipts?.length ?? 0;
      const out = typeof item.output === "string" ? item.output : "";
      return sources <= INLINE_DETAIL_MAX_SOURCES && isShortDetailText(out);
    }
    case "agentMail":
      return (
        isShortDetailText(item.text) &&
        (item.sourceReceipts?.length ?? 0) <= INLINE_DETAIL_MAX_SOURCES
      );
    case "agentMessage":
      return isShortDetailText(item.text);
    default:
      return isShortDetailText(JSON.stringify(item, null, 2));
  }
}
