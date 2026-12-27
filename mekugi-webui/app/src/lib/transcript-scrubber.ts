import { date } from "./format";
import { isUser, responseText } from "./kinds";
import type { Entry } from "./protocol";

export type ScrubberRole = "user" | "answer";

export interface ScrubberLandmark {
  id: string;
  seq: number;
  turnId?: string;
  itemId?: string;
  role: ScrubberRole;
  turnIndex: number;
  at?: string;
  snippet: string;
}

export interface ScrubberSourceRow {
  id: string;
  entry: Entry;
}

export interface ScrubberWindow {
  start: number;
  end: number;
  hasAbove: boolean;
  hasBelow: boolean;
}

const MAX_SNIPPET_LENGTH = 140;
const DEFAULT_DRAG_PITCH_PX = 16;

export function summarizeSnippet(raw: string): string {
  const fence = /```[\s\S]*?```/g;
  const inlineCode = /`([^`]+)`/g;
  const cleaned = raw
    .replace(fence, " [code] ")
    .replace(inlineCode, "$1")
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/^>\s?/gm, "")
    .replace(/^\s*[-*+]\s+/gm, "")
    .replace(/(\*\*|__|~~)(.*?)\1/g, "$2")
    .replace(/([*_])(.*?)\1/g, "$2")
    .replace(/\s+/g, " ")
    .trim();
  if (cleaned.length <= MAX_SNIPPET_LENGTH) return cleaned;
  return cleaned.slice(0, MAX_SNIPPET_LENGTH - 1).trimEnd() + "…";
}

function isUserLandmark(entry: Entry): boolean {
  return isUser(entry) || entry.kind === "user";
}

export function extractLandmarkSnippet(entry: Entry): string {
  if (isUserLandmark(entry)) {
    return summarizeSnippet(entry.text ?? "") || "Message";
  }
  const response = responseText(entry.kind, entry.text, entry.values?.[0]?.body);
  return summarizeSnippet(response) || "Answer";
}

function isAnswerEntry(entry: Entry): boolean {
  if (entry.assignment) return false;
  if (responseText(entry.kind, entry.text, entry.values?.[0]?.body)) return true;
  return (
    !!entry.running &&
    (entry.kind === "reply" ||
      entry.kind === "text" ||
      entry.kind === "final" ||
      entry.kind === "assistant")
  );
}

export function extractLandmarks(
  rows: readonly ScrubberSourceRow[],
  options?: { lazySnippets?: boolean },
): ScrubberLandmark[] {
  const out: ScrubberLandmark[] = [];
  const lazy = !!options?.lazySnippets;
  let turnIndex = 0;

  for (const row of rows) {
    const entry = row.entry;
    const at = entry.observed ? date(entry.observed).slice(11) : undefined;
    if (isUserLandmark(entry)) {
      turnIndex += 1;
      out.push({
        id: row.id,
        seq: entry.seq,
        turnId: entry.turnId,
        itemId: entry.itemId,
        role: "user",
        turnIndex,
        at,
        snippet: lazy ? "" : summarizeSnippet(entry.text ?? "") || "Message",
      });
      continue;
    }
    if (!isAnswerEntry(entry)) continue;
    const effectiveTurn = turnIndex > 0 ? turnIndex : 1;
    out.push({
      id: row.id,
      seq: entry.seq,
      turnId: entry.turnId,
      itemId: entry.itemId,
      role: "answer",
      turnIndex: effectiveTurn,
      at,
      snippet: lazy ? "" : extractLandmarkSnippet(entry),
    });
  }

  return out;
}

export function computeScrubberWindow(
  total: number,
  centerIndex: number,
  maxVisible = 24,
): ScrubberWindow {
  if (total <= 0) return { start: 0, end: 0, hasAbove: false, hasBelow: false };
  if (total <= maxVisible) {
    return { start: 0, end: total, hasAbove: false, hasBelow: false };
  }
  const clamped = Math.max(0, Math.min(total - 1, centerIndex));
  const half = Math.floor(maxVisible / 2);
  let start = clamped - half;
  let end = start + maxVisible;
  if (start < 0) {
    start = 0;
    end = maxVisible;
  } else if (end > total) {
    end = total;
    start = total - maxVisible;
  }
  return {
    start,
    end,
    hasAbove: start > 0,
    hasBelow: end < total,
  };
}

export function dragDeltaIndex(
  startIndex: number,
  startY: number,
  currentY: number,
  total: number,
  pitchPx = DEFAULT_DRAG_PITCH_PX,
): number {
  if (total <= 1) return 0;
  const step = pitchPx > 0 ? Math.round((currentY - startY) / pitchPx) : 0;
  return Math.max(0, Math.min(total - 1, startIndex + step));
}

export function resolveLandmarkIndexById(
  landmarks: readonly Pick<ScrubberLandmark, "id">[],
  id: string | undefined,
  fallbackIndex: number,
): number {
  if (!landmarks.length) return 0;
  const clampedFallback = Math.max(0, Math.min(landmarks.length - 1, fallbackIndex));
  if (id !== undefined) {
    if (landmarks[clampedFallback]?.id === id) return clampedFallback;
    const found = landmarks.findIndex((item) => item.id === id);
    if (found >= 0) return found;
  }
  return clampedFallback;
}

export function findActiveLandmarkIndexByProbe(
  count: number,
  offsetAt: (index: number) => number | undefined,
  anchorOffset: number,
): number {
  if (count <= 0) return 0;
  let lo = 0;
  let hi = count - 1;
  let best = 0;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const offset = offsetAt(mid);
    if (offset === undefined || offset <= anchorOffset) {
      best = mid;
      lo = mid + 1;
    } else {
      hi = mid - 1;
    }
  }
  return best;
}
