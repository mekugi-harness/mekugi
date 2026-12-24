import type { Entry, ThreadItem } from "./protocol";
import { mcpToolEnvelope } from "./stream.svelte";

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
    case "commandExecution": {
      const script = textMetrics(item.display?.script ?? item.command);
      const output = textMetrics(item.aggregatedOutput ?? "");
      return (
        script.lines + output.lines <= INLINE_DETAIL_MAX_LINES &&
        script.chars + output.chars <= INLINE_DETAIL_MAX_CHARS
      );
    }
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
