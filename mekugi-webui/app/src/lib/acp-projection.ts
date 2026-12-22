import type {
  AcpAgentCatalog,
  AcpAvailableCommand,
  AcpConfigOption,
  AcpContentBlock,
  AcpModeState,
  AcpModelState,
  AcpPendingPermission,
  AcpPlanEntry,
  AcpSessionUpdate,
  AcpToolContent,
  AcpToolLocation,
} from "./acp-transport";
import {
  asJsonRecord,
  extractMcpEnvelope,
  parseCodeModeOutput,
  projectCodeModeValues,
  projectMcpToolValue,
  type AcpCodeModeCell,
  type AcpEmittedFigure,
  type AcpMcpMeta,
} from "./acp-code-mode";
import { parseFigure } from "./figure";
import type { Entry, Model, ReasoningEffort, Value } from "./protocol";

export type { AcpCodeModeCell, AcpEmittedFigure, AcpMcpMeta };

export type AcpTextSegment =
  | { kind: "markdown"; text: string }
  | { kind: "figure"; id?: string; raw?: string; label?: string };

export type AcpToolStatus = "pending" | "in_progress" | "completed" | "failed";

export interface AcpDiffBlock {
  path: string;
  beforePath?: string;
  afterPath?: string;
  diff: string;
}

export interface AcpUserImage {
  data: string;
  mimeType: string;
}

export type AcpProjectedItem =
  | {
      kind: "user";
      id: string;
      text: string;
      images?: AcpUserImage[];
    }
  | {
      kind: "assistant";
      id: string;
      text: string;
      segments: AcpTextSegment[];
      streaming?: boolean;
    }
  | {
      kind: "thought";
      id: string;
      text: string;
      streaming?: boolean;
    }
  | {
      kind: "tool_call";
      id: string;
      toolCallId: string;
      title: string;
      toolKind?: string;
      status: AcpToolStatus;
      codeMode?: AcpCodeModeCell;
      mcp?: AcpMcpMeta;
      rawInput?: unknown;
      rawOutput?: unknown;
      outputText?: string;
      diffs: AcpDiffBlock[];
      locations: AcpToolLocation[];
    }
  | {
      kind: "plan";
      id: string;
      entries: AcpPlanEntry[];
    };

export interface AcpProjectionState {
  items: AcpProjectedItem[];
  title?: string;
  modes?: AcpModeState;
  models?: AcpModelState;
  configOptions: AcpConfigOption[];
  availableCommands: AcpAvailableCommand[];
  pendingPermissions: AcpPendingPermission[];
  usage?: { used: number; size: number };
  seq: number;
}

const STANDALONE_FIGURE_LINK_RE =
  /^[ \t]*(?:[-*+][ \t]+)?\[([^\]]*)\]\(mekugi:figure\/([A-Za-z0-9_-]{4,64})\)[ \t]*\r?$/;
const STANDALONE_FIGURE_TAG_RE = /^[ \t]*<MekugiFigure\s+([^>]*?)\/>[ \t]*\r?$/;
const FIGURE_ID_RE = /^[A-Za-z0-9_-]{4,64}$/;

const NAMED_ENTITIES: Record<string, string> = {
  amp: "&",
  apos: "'",
  gt: ">",
  lt: "<",
  nbsp: " ",
  quot: '"',
};
const ENTITY_RE = /&(?:#x([0-9a-fA-F]+)|#(\d+)|(amp|apos|gt|lt|nbsp|quot));/gi;

function decodeHtmlEntities(value: string): string {
  return value.replace(ENTITY_RE, (match, hex?: string, dec?: string, named?: string) => {
    if (hex) {
      const code = Number.parseInt(hex, 16);
      return Number.isFinite(code) && code >= 0 && code <= 0x10ffff
        ? String.fromCodePoint(code)
        : match;
    }
    if (dec) {
      const code = Number.parseInt(dec, 10);
      return Number.isFinite(code) && code >= 0 && code <= 0x10ffff
        ? String.fromCodePoint(code)
        : match;
    }
    if (named) return NAMED_ENTITIES[named.toLowerCase()] ?? match;
    return match;
  });
}

function matchFenceOpen(
  source: string,
  lineStart: number,
): { char: string; length: number; info: string; lineEnd: number } | undefined {
  let i = lineStart;
  let spaces = 0;
  while (i < source.length && source[i] === " " && spaces < 3) {
    i++;
    spaces++;
  }
  const ch = source[i];
  if (ch !== "`" && ch !== "~") return undefined;
  let length = 0;
  while (i + length < source.length && source[i + length] === ch) length++;
  if (length < 3) return undefined;

  let lineEnd = source.indexOf("\n", i + length);
  if (lineEnd === -1) lineEnd = source.length;
  else lineEnd += 1;

  const info = source.slice(i + length, lineEnd).trim();
  if (ch === "`" && info.includes("`")) return undefined;
  return { char: ch, length, info, lineEnd };
}

function isFenceClose(
  source: string,
  lineStart: number,
  fenceChar: string,
  fenceLength: number,
): number | undefined {
  let i = lineStart;
  let spaces = 0;
  while (i < source.length && source[i] === " " && spaces < 3) {
    i++;
    spaces++;
  }
  let count = 0;
  while (i + count < source.length && source[i + count] === fenceChar) count++;
  if (count < fenceLength) return undefined;
  i += count;
  while (i < source.length && (source[i] === " " || source[i] === "\t" || source[i] === "\r")) {
    i++;
  }
  if (i === source.length) return i;
  if (source[i] === "\n") return i + 1;
  return undefined;
}

function parseStandaloneFigureLine(
  source: string,
  lineStart: number,
): { end: number; id: string; label?: string } | undefined {
  const nl = source.indexOf("\n", lineStart);
  const lineEnd = nl === -1 ? source.length : nl + 1;
  const line = nl === -1 ? source.slice(lineStart) : source.slice(lineStart, nl);

  const linkMatch = STANDALONE_FIGURE_LINK_RE.exec(line);
  if (linkMatch) {
    const label = linkMatch[1].trim() || undefined;
    return { end: lineEnd, id: linkMatch[2], label };
  }

  const tagMatch = STANDALONE_FIGURE_TAG_RE.exec(line);
  if (tagMatch) {
    const attrs = new Map<string, string>();
    const attrRe = /([A-Za-z0-9_:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
    let m: RegExpExecArray | null;
    while ((m = attrRe.exec(tagMatch[1])) !== null) {
      attrs.set(m[1].toLowerCase(), decodeHtmlEntities(m[2] ?? m[3] ?? "").trim());
    }
    const id = attrs.get("id") ?? "";
    if (FIGURE_ID_RE.test(id)) {
      return { end: lineEnd, id, label: attrs.get("label") || undefined };
    }
  }

  return undefined;
}

function isFigureFenceInfo(info: string): boolean {
  return (info.split(/\s+/, 1)[0]?.toLowerCase() ?? "") === "mekugi-figure";
}

export function parseAcpFigureSegments(source: string): AcpTextSegment[] {
  if (
    !source.includes("mekugi:figure/") &&
    !source.includes("<MekugiFigure") &&
    !source.includes("mekugi-figure")
  ) {
    return source.trim() ? [{ kind: "markdown", text: source }] : [];
  }

  const segments: AcpTextSegment[] = [];
  let cursor = 0;
  let i = 0;
  let foundFigure = false;

  const flushMarkdown = (upTo: number) => {
    if (upTo <= cursor) return;
    const chunk = source.slice(cursor, upTo).trim();
    if (chunk) segments.push({ kind: "markdown", text: chunk });
  };

  while (i < source.length) {
    const fence = matchFenceOpen(source, i);
    if (fence) {
      let pos = fence.lineEnd;
      let closeStart: number | undefined;
      let closeEnd: number | undefined;
      while (pos < source.length) {
        const closed = isFenceClose(source, pos, fence.char, fence.length);
        if (closed !== undefined) {
          closeStart = pos;
          closeEnd = closed;
          break;
        }
        const nl = source.indexOf("\n", pos);
        pos = nl === -1 ? source.length : nl + 1;
      }
      if (isFigureFenceInfo(fence.info) && closeStart !== undefined && closeEnd !== undefined) {
        const raw = source.slice(fence.lineEnd, closeStart).trim();
        if (raw && parseFigure(raw).kind !== "fallback") {
          foundFigure = true;
          flushMarkdown(i);
          segments.push({ kind: "figure", raw });
          cursor = closeEnd;
          i = closeEnd;
          continue;
        }
      }
      i = closeEnd ?? pos;
      continue;
    }

    const figureRef = parseStandaloneFigureLine(source, i);
    if (figureRef) {
      foundFigure = true;
      flushMarkdown(i);
      segments.push({ kind: "figure", id: figureRef.id, label: figureRef.label });
      cursor = figureRef.end;
      i = figureRef.end;
      continue;
    }

    const nl = source.indexOf("\n", i);
    i = nl === -1 ? source.length : nl + 1;
  }

  if (!foundFigure) {
    return source.trim() ? [{ kind: "markdown", text: source }] : [];
  }

  flushMarkdown(source.length);
  return segments;
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return asJsonRecord(value);
}

function firstNonEmptyLine(text: string): string {
  for (const line of text.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (trimmed && !trimmed.startsWith("//")) return trimmed;
  }
  for (const line of text.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (trimmed) return trimmed;
  }
  return "";
}

function extractOutputFromRaw(rawOutput: unknown): {
  stdout?: string;
  stderr?: string;
  exitCode?: number;
  text?: string;
} {
  if (rawOutput === undefined || rawOutput === null) return {};
  if (typeof rawOutput === "string") {
    const parsed = asRecord(rawOutput);
    if (parsed) return extractOutputFromRaw(parsed);
    return { stdout: rawOutput, text: rawOutput };
  }
  const obj = asRecord(rawOutput);
  if (!obj) {
    const text = JSON.stringify(rawOutput, null, 2);
    return { stdout: text, text };
  }

  // Unwrap MCP tool result envelope: { content: [{ type: "text", text }], isError?: boolean }
  if (Array.isArray(obj.content)) {
    const parts: string[] = [];
    for (const block of obj.content) {
      const rec = asRecord(block);
      if (rec?.type === "text" && typeof rec.text === "string") {
        parts.push(rec.text);
      }
    }
    if (parts.length) {
      const joined = parts.join("\n");
      const inner = asRecord(joined);
      if (
        inner &&
        ("stdout" in inner || "stderr" in inner || "output" in inner || "result" in inner)
      ) {
        return extractOutputFromRaw(inner);
      }
      return { stdout: joined, text: joined };
    }
  }

  const stdout =
    typeof obj.stdout === "string"
      ? obj.stdout
      : typeof obj.output === "string"
        ? obj.output
        : typeof obj.result === "string"
          ? obj.result
          : undefined;
  const stderr =
    typeof obj.stderr === "string"
      ? obj.stderr
      : typeof obj.error === "string"
        ? obj.error
        : undefined;
  const exitCode =
    typeof obj.exitCode === "number"
      ? obj.exitCode
      : typeof obj.exit_code === "number"
        ? obj.exit_code
        : undefined;

  if (stdout !== undefined || stderr !== undefined || exitCode !== undefined) {
    const combined = [stdout, stderr].filter(Boolean).join("\n");
    return { stdout, stderr, exitCode, text: combined || undefined };
  }

  const text = JSON.stringify(obj, null, 2);
  return { stdout: text, text };
}

function extractToolContent(content: AcpToolContent[] | undefined): {
  text?: string;
  diffs: AcpDiffBlock[];
} {
  if (!Array.isArray(content) || !content.length) return { diffs: [] };
  const textParts: string[] = [];
  const diffs: AcpDiffBlock[] = [];
  for (const item of content) {
    if (!item || typeof item !== "object") continue;
    if (item.type === "content" && item.content?.type === "text" && item.content.text) {
      textParts.push(item.content.text);
    } else if (item.type === "diff" && typeof item.path === "string") {
      diffs.push(buildUnifiedDiffBlock(item.path, item.oldText, item.newText ?? ""));
    }
  }
  return {
    text: textParts.length ? textParts.join("\n") : undefined,
    diffs,
  };
}

// Builds a unified diff suitable for Mekugi's DiffView.svelte from ACP's oldText/newText payload.
export function buildUnifiedDiffBlock(
  path: string,
  oldText: string | null | undefined,
  newText: string,
): AcpDiffBlock {
  const before = oldText ?? "";
  const isCreate = oldText === null || oldText === undefined;
  const oldLines = isCreate ? [] : before.length ? before.split("\n") : [];
  const newLines = newText.length ? newText.split("\n") : [];

  let prefix = 0;
  const minLen = Math.min(oldLines.length, newLines.length);
  while (prefix < minLen && oldLines[prefix] === newLines[prefix]) prefix++;

  let suffix = 0;
  while (
    suffix < minLen - prefix &&
    oldLines[oldLines.length - 1 - suffix] === newLines[newLines.length - 1 - suffix]
  ) {
    suffix++;
  }

  const ctx = 3;
  const hunkOldStart = Math.max(0, prefix - ctx);
  const hunkNewStart = Math.max(0, prefix - ctx);
  const oldChangedEnd = oldLines.length - suffix;
  const newChangedEnd = newLines.length - suffix;
  const hunkOldEnd = Math.min(oldLines.length, oldChangedEnd + ctx);
  const hunkNewEnd = Math.min(newLines.length, newChangedEnd + ctx);

  const lines: string[] = [];
  if (hunkOldStart < hunkOldEnd || hunkNewStart < hunkNewEnd) {
    const oldCount = hunkOldEnd - hunkOldStart;
    const newCount = hunkNewEnd - hunkNewStart;
    lines.push(`@@ -${hunkOldStart + 1},${oldCount} +${hunkNewStart + 1},${newCount} @@`);
    for (let i = hunkOldStart; i < prefix; i++) lines.push(` ${oldLines[i]}`);
    for (let i = prefix; i < oldChangedEnd; i++) lines.push(`-${oldLines[i]}`);
    for (let i = prefix; i < newChangedEnd; i++) lines.push(`+${newLines[i]}`);
    for (let i = oldChangedEnd; i < hunkOldEnd; i++) lines.push(` ${oldLines[i]}`);
  }

  return {
    path,
    beforePath: isCreate ? undefined : path,
    afterPath: path,
    diff: lines.join("\n"),
  };
}

const CODE_MODE_EXPLICIT_EXEC_TITLE_RE =
  /(?:^|[/:._\s-])(mekugi[-_](?:devbox|mcp)[/:._-]?exec|code_mode)(?:$|[(\s:])/i;
const CODE_MODE_EXEC_TITLE_RE = /(?:^|[/:._\s-])exec(?:$|[(\s:])/i;
const CODE_MODE_WAIT_TITLE_RE =
  /(?:^|[/:._\s-])(mekugi[-_](?:devbox|mcp)[/:._-]?wait|wait)(?:$|[(\s:])/i;

export function detectCodeModeCell(
  title: string,
  toolKind: string | undefined,
  rawInput: unknown,
  rawOutput: unknown,
  contentText?: string,
): AcpCodeModeCell | undefined {
  const envelope = extractMcpEnvelope(rawInput);
  const inputObj = envelope.args;
  const toolLower = envelope.tool?.toLowerCase() ?? "";
  const serverLower = envelope.server?.toLowerCase() ?? "";
  const lower = title.toLowerCase();
  const isMekugiServer = serverLower.includes("mekugi") || serverLower.includes("devbox");

  const isWait =
    (toolLower === "wait" &&
      (isMekugiServer || inputObj?.cell_id !== undefined || inputObj?.job_id !== undefined)) ||
    (CODE_MODE_WAIT_TITLE_RE.test(lower) &&
      (lower.includes("mekugi") ||
        lower.includes("devbox") ||
        inputObj?.cell_id !== undefined ||
        inputObj?.cellId !== undefined ||
        inputObj?.job_id !== undefined ||
        inputObj?.jobId !== undefined ||
        inputObj?.id !== undefined));

  const code = typeof inputObj?.code === "string" ? inputObj.code : undefined;
  const isExec =
    (toolLower === "exec" && (isMekugiServer || code !== undefined)) ||
    CODE_MODE_EXPLICIT_EXEC_TITLE_RE.test(lower) ||
    (CODE_MODE_EXEC_TITLE_RE.test(lower) && (isMekugiServer || code !== undefined)) ||
    (code !== undefined &&
      (isMekugiServer ||
        toolKind === "execute" ||
        lower.includes("exec") ||
        lower.includes("mekugi") ||
        lower.includes("devbox") ||
        lower.includes("code")));

  if (!isExec && !isWait) return undefined;

  const workdir =
    typeof inputObj?.workdir === "string"
      ? inputObj.workdir
      : typeof inputObj?.cwd === "string"
        ? inputObj.cwd
        : undefined;
  const box = typeof inputObj?.box === "string" ? inputObj.box : undefined;

  const parsedOut = extractOutputFromRaw(rawOutput);
  const rawStdout = parsedOut.stdout ?? contentText;
  const parsedCodeModeOut = parseCodeModeOutput(rawStdout);
  const stdout = parsedCodeModeOut.outputText;
  const stderr = parsedOut.stderr;
  const exitCode = parsedOut.exitCode;
  const figures = parsedCodeModeOut.figures.length ? parsedCodeModeOut.figures : undefined;

  if (isWait) {
    const cellId =
      typeof inputObj?.cell_id === "string"
        ? inputObj.cell_id
        : typeof inputObj?.cellId === "string"
          ? inputObj.cellId
          : typeof inputObj?.job_id === "string"
            ? inputObj.job_id
            : typeof inputObj?.jobId === "string"
              ? inputObj.jobId
              : typeof inputObj?.id === "string"
                ? inputObj.id
                : undefined;
    return {
      mode: "wait",
      cellId,
      workdir,
      box,
      stdout,
      stderr,
      exitCode,
      durationMs: parsedCodeModeOut.durationMs,
      scriptFailed: parsedCodeModeOut.scriptFailed || undefined,
      errorText: parsedCodeModeOut.errorText,
      figures,
      summary: cellId ? `wait(${cellId})` : title || "wait",
    };
  }

  const summary = (code ? firstNonEmptyLine(code) : "") || title || "exec";
  return {
    mode: "exec",
    code,
    workdir,
    box,
    stdout,
    stderr,
    exitCode,
    durationMs: parsedCodeModeOut.durationMs,
    scriptFailed: parsedCodeModeOut.scriptFailed || undefined,
    errorText: parsedCodeModeOut.errorText,
    figures,
    summary,
  };
}

function detectMcpMeta(title: string, rawInput: unknown): AcpMcpMeta | undefined {
  const env = extractMcpEnvelope(rawInput);
  if (env.tool) {
    return { server: env.server, tool: env.tool, args: env.args };
  }
  const match = /^MCP Tool\s+(.+)$/i.exec(title.trim());
  if (match) {
    return { tool: match[1].trim(), args: env.args };
  }
  return undefined;
}

function normalizeToolStatus(status: string | undefined, fallback: AcpToolStatus): AcpToolStatus {
  if (
    status === "pending" ||
    status === "in_progress" ||
    status === "completed" ||
    status === "failed"
  ) {
    return status;
  }
  return fallback;
}

function contentBlockText(content: AcpContentBlock | AcpToolContent[] | undefined): string {
  if (!content || Array.isArray(content)) return "";
  if (content.type === "text") return content.text ?? "";
  return "";
}

function contentBlockImage(
  content: AcpContentBlock | AcpToolContent[] | undefined,
): AcpUserImage | undefined {
  if (!content || Array.isArray(content)) return undefined;
  if (
    content.type === "image" &&
    typeof content.data === "string" &&
    typeof content.mimeType === "string"
  ) {
    return { data: content.data, mimeType: content.mimeType };
  }
  return undefined;
}

export function createAcpProjectionState(): AcpProjectionState {
  return {
    items: [],
    configOptions: [],
    availableCommands: [],
    pendingPermissions: [],
    seq: 0,
  };
}

function stopTrailingStreaming(items: AcpProjectedItem[]): AcpProjectedItem[] {
  const last = items.at(-1);
  if (!last || (last.kind !== "assistant" && last.kind !== "thought") || !last.streaming) {
    return items;
  }
  const next = items.slice();
  next[next.length - 1] = { ...last, streaming: false };
  return next;
}

export function finalizeAcpStreaming(state: AcpProjectionState): AcpProjectionState {
  const items = state.items.map((item) =>
    (item.kind === "assistant" || item.kind === "thought") && item.streaming
      ? { ...item, streaming: false }
      : item,
  );
  return { ...state, items };
}

export function appendAcpUserMessage(
  state: AcpProjectionState,
  text: string,
  images?: AcpUserImage[],
): AcpProjectionState {
  const seq = state.seq + 1;
  const items = stopTrailingStreaming(state.items);
  return {
    ...state,
    seq,
    items: [
      ...items,
      {
        kind: "user",
        id: `user-${seq}`,
        text,
        ...(images?.length ? { images } : {}),
      },
    ],
  };
}

export function applyAcpSessionUpdate(
  state: AcpProjectionState,
  update: AcpSessionUpdate,
): AcpProjectionState {
  if (!update || typeof update !== "object") return state;

  switch (update.sessionUpdate) {
    case "agent_message_chunk": {
      const chunk = contentBlockText(update.content);
      if (!chunk) return state;
      const last = state.items.at(-1);
      if (last && last.kind === "assistant") {
        const text = last.text + chunk;
        const next = state.items.slice();
        next[next.length - 1] = {
          ...last,
          text,
          segments: parseAcpFigureSegments(text),
          streaming: true,
        };
        return { ...state, items: next };
      }
      const seq = state.seq + 1;
      const items = stopTrailingStreaming(state.items);
      return {
        ...state,
        seq,
        items: [
          ...items,
          {
            kind: "assistant",
            id: `assistant-${seq}`,
            text: chunk,
            segments: parseAcpFigureSegments(chunk),
            streaming: true,
          },
        ],
      };
    }

    case "user_message_chunk": {
      const chunk = contentBlockText(update.content);
      const image = contentBlockImage(update.content);
      if (!chunk && !image) return state;
      const last = state.items.at(-1);
      if (last && last.kind === "user") {
        const next = state.items.slice();
        next[next.length - 1] = {
          ...last,
          text: last.text + chunk,
          ...(image ? { images: [...(last.images ?? []), image] } : {}),
        };
        return { ...state, items: next };
      }
      const seq = state.seq + 1;
      const items = stopTrailingStreaming(state.items);
      return {
        ...state,
        seq,
        items: [
          ...items,
          {
            kind: "user",
            id: `user-${seq}`,
            text: chunk,
            ...(image ? { images: [image] } : {}),
          },
        ],
      };
    }

    case "agent_thought_chunk": {
      const chunk = contentBlockText(update.content);
      if (!chunk) return state;
      const last = state.items.at(-1);
      if (last && last.kind === "thought") {
        const next = state.items.slice();
        next[next.length - 1] = {
          ...last,
          text: last.text + chunk,
          streaming: true,
        };
        return { ...state, items: next };
      }
      const seq = state.seq + 1;
      const items = stopTrailingStreaming(state.items);
      return {
        ...state,
        seq,
        items: [
          ...items,
          {
            kind: "thought",
            id: `thought-${seq}`,
            text: chunk,
            streaming: true,
          },
        ],
      };
    }

    case "tool_call":
    case "tool_call_update": {
      const toolCallId = update.toolCallId ?? `tool-${state.seq + 1}`;
      const existingIndex = state.items.findIndex(
        (item) => item.kind === "tool_call" && item.toolCallId === toolCallId,
      );
      const existing =
        existingIndex >= 0
          ? (state.items[existingIndex] as Extract<AcpProjectedItem, { kind: "tool_call" }>)
          : undefined;

      const title = update.title ?? existing?.title ?? "Tool call";
      const toolKind = update.kind ?? existing?.toolKind;
      const status = normalizeToolStatus(
        update.status,
        existing?.status ?? (update.sessionUpdate === "tool_call" ? "in_progress" : "in_progress"),
      );
      const rawInput =
        update.rawInput !== undefined
          ? update.rawInput
          : (update as Record<string, unknown>).args !== undefined
            ? (update as Record<string, unknown>).args
            : existing?.rawInput;
      const rawOutput = update.rawOutput !== undefined ? update.rawOutput : existing?.rawOutput;
      const contentArray = Array.isArray(update.content) ? update.content : undefined;
      const extracted = extractToolContent(contentArray);
      const rawText = extractOutputFromRaw(rawOutput).text;
      const outputText = extracted.text ?? rawText ?? existing?.outputText;
      const diffs = extracted.diffs.length ? extracted.diffs : (existing?.diffs ?? []);
      const locations = Array.isArray(update.locations)
        ? update.locations
        : (existing?.locations ?? []);
      const codeMode = detectCodeModeCell(
        title,
        toolKind,
        rawInput,
        rawOutput,
        extracted.text ?? existing?.outputText,
      );
      const mcp = codeMode ? undefined : (detectMcpMeta(title, rawInput) ?? existing?.mcp);

      if (existing) {
        const next = state.items.slice();
        next[existingIndex] = {
          ...existing,
          title,
          toolKind,
          status,
          rawInput,
          rawOutput,
          outputText,
          diffs,
          locations,
          codeMode,
          mcp,
        };
        return { ...state, items: next };
      }

      const seq = state.seq + 1;
      const items = stopTrailingStreaming(state.items);
      return {
        ...state,
        seq,
        items: [
          ...items,
          {
            kind: "tool_call",
            id: `tool-${toolCallId}-${seq}`,
            toolCallId,
            title,
            toolKind,
            status,
            rawInput,
            rawOutput,
            outputText,
            diffs,
            locations,
            codeMode,
            mcp,
          },
        ],
      };
    }

    case "plan": {
      const entries = Array.isArray(update.entries) ? update.entries : [];
      const last = state.items.at(-1);
      if (last && last.kind === "plan") {
        const next = state.items.slice();
        next[next.length - 1] = { ...last, entries };
        return { ...state, items: next };
      }
      const seq = state.seq + 1;
      const items = stopTrailingStreaming(state.items);
      return {
        ...state,
        seq,
        items: [
          ...items,
          {
            kind: "plan",
            id: `plan-${seq}`,
            entries,
          },
        ],
      };
    }

    case "available_commands_update": {
      const availableCommands = Array.isArray(update.availableCommands)
        ? update.availableCommands
        : [];
      return { ...state, availableCommands };
    }

    case "current_mode_update": {
      if (typeof update.currentModeId !== "string") return state;
      return {
        ...state,
        modes: {
          ...state.modes,
          currentModeId: update.currentModeId,
        },
      };
    }

    case "config_option_update": {
      const configOptions = Array.isArray(update.configOptions) ? update.configOptions : [];
      return { ...state, configOptions };
    }

    case "session_info_update": {
      if (typeof update.title === "string" && update.title.trim()) {
        return { ...state, title: update.title.trim() };
      }
      return state;
    }

    case "usage_update": {
      const rec = update as Record<string, unknown>;
      const used = typeof rec.used === "number" ? rec.used : undefined;
      const size = typeof rec.size === "number" ? rec.size : undefined;
      if (used !== undefined && size !== undefined && size > 0) {
        return { ...state, usage: { used, size } };
      }
      return state;
    }

    default:
      return state;
  }
}

export function applyAcpPermissionRequest(
  state: AcpProjectionState,
  permission: AcpPendingPermission,
): AcpProjectionState {
  if (state.pendingPermissions.some((p) => p.requestId === permission.requestId)) {
    return state;
  }
  return {
    ...state,
    pendingPermissions: [...state.pendingPermissions, permission],
  };
}

export function applyAcpPermissionResolved(
  state: AcpProjectionState,
  requestId: string,
): AcpProjectionState {
  if (!state.pendingPermissions.some((p) => p.requestId === requestId)) {
    return state;
  }
  return {
    ...state,
    pendingPermissions: state.pendingPermissions.filter((p) => p.requestId !== requestId),
  };
}

export interface AcpCatalogView {
  models: Model[];
  currentModel: string;
  currentEffort: string;
  modes: Array<{ id: string; name: string; description?: string }>;
  currentMode: string;
  modelConfigId?: string;
  effortConfigId?: string;
  modeConfigId?: string;
}

function flattenConfigSelectOptions(
  option: AcpConfigOption | undefined,
): Array<{ value: string; name: string; description?: string }> {
  if (!option?.options?.length) return [];
  const out: Array<{ value: string; name: string; description?: string }> = [];
  for (const entry of option.options) {
    if ("options" in entry && Array.isArray(entry.options)) {
      for (const sub of entry.options) {
        out.push({ value: sub.value, name: sub.name, description: sub.description });
      }
    } else if ("value" in entry) {
      out.push({ value: entry.value, name: entry.name, description: entry.description });
    }
  }
  return out;
}

export function acpCatalogToModels(catalog?: AcpAgentCatalog): AcpCatalogView {
  const configOptions = catalog?.configOptions ?? [];
  const modelOpt = configOptions.find((o) => o.category === "model" || o.id === "model");
  const effortOpt = configOptions.find(
    (o) => o.category === "thought_level" || o.id === "thought_level",
  );
  const modeOpt = configOptions.find((o) => o.category === "mode" || o.id === "mode");

  const effortItems = flattenConfigSelectOptions(effortOpt);
  const supportedReasoningEfforts = effortItems.map((item) => ({
    reasoningEffort: item.value as ReasoningEffort,
    description: item.name,
  }));
  const currentEffort = effortOpt?.currentValue ?? effortItems[0]?.value ?? "";

  const modelItems = flattenConfigSelectOptions(modelOpt);
  const makeModel = (id: string, displayName: string, description: string): Model =>
    ({
      id,
      model: id,
      displayName,
      description,
      supportedReasoningEfforts,
      defaultReasoningEffort: (currentEffort || "medium") as ReasoningEffort,
      isDefault: false,
      hidden: false,
      upgrade: null,
      upgradeInfo: null,
      availabilityNux: null,
      modelSpecialty: null,
      inputModalities: ["text", "image"],
      supportsPersonality: false,
      supportedInApi: true,
      reasoningEffort: (currentEffort || "medium") as ReasoningEffort,
    }) as unknown as Model;

  const models: Model[] = modelItems.length
    ? modelItems.map((item) =>
        makeModel(item.value, item.name || item.value, item.description ?? ""),
      )
    : (catalog?.models?.availableModels ?? []).map((item) =>
        makeModel(item.modelId, item.name || item.modelId, item.description ?? ""),
      );

  const currentModel =
    modelOpt?.currentValue ?? catalog?.models?.currentModelId ?? models[0]?.id ?? "";

  const modeItems = flattenConfigSelectOptions(modeOpt);
  const modes: Array<{ id: string; name: string; description?: string }> = modeItems.length
    ? modeItems.map((item) => ({
        id: item.value,
        name: item.name || item.value,
        description: item.description,
      }))
    : (catalog?.modes?.availableModes ?? []);
  const currentMode = modeOpt?.currentValue ?? catalog?.modes?.currentModeId ?? modes[0]?.id ?? "";

  return {
    models,
    currentModel,
    currentEffort,
    modes,
    currentMode,
    modelConfigId: modelOpt?.id,
    effortConfigId: effortOpt?.id,
    modeConfigId: modeOpt?.id,
  };
}

export function extractThoughtFirstLine(text: string): string {
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    const cleaned = line
      .replace(/^#{1,6}\s+/, "")
      .replace(/^\*\*(.+)\*\*$/, "$1")
      .trim();
    if (cleaned) return cleaned;
  }
  return "Thinking";
}

export interface AcpFigureLookup {
  status: "loading" | "ready" | "error";
  raw?: string;
  error?: string;
}

function clampLabel(raw: string): string {
  const first =
    raw
      .split(/\r?\n/)
      .find((l) => l.trim().length > 0)
      ?.trim() ?? raw.trim();
  return first.length > 120 ? first.slice(0, 117) + "…" : first;
}

export function projectAcpToEntries(
  projection: AcpProjectionState,
  figures: ReadonlyMap<string, AcpFigureLookup> | Record<string, AcpFigureLookup>,
  activeTurnId?: string,
): Entry[] {
  const lookupFigure = (id: string): AcpFigureLookup | undefined =>
    figures instanceof Map ? figures.get(id) : (figures as Record<string, AcpFigureLookup>)[id];

  const entries: Entry[] = [];
  let seq = 1;
  let turnNum = 0;
  let currentTurnId: string | undefined;

  const embeddedFigureIds = new Set<string>();
  for (const item of projection.items) {
    if (item.kind !== "assistant") continue;
    for (const seg of item.segments) {
      if (seg.kind === "figure" && seg.id) embeddedFigureIds.add(seg.id);
    }
  }

  const pushFigureById = (
    itemId: string,
    turnId: string | undefined,
    id: string | undefined,
    label: string | undefined,
  ) => {
    const fig = id ? lookupFigure(id) : undefined;
    if (fig?.status === "ready" && fig.raw) {
      entries.push({
        seq: seq++,
        position: seq - 1,
        turnId,
        itemId,
        kind: "figure",
        text: fig.raw,
      });
    } else {
      entries.push({
        seq: seq++,
        position: seq - 1,
        turnId,
        itemId,
        kind: "tool",
        running: !fig || fig.status === "loading",
        values: [
          {
            kind: "tool",
            verb: "Figure",
            label: label || id || "Figure",
            body: fig?.error,
            failed: fig?.status === "error",
            running: !fig || fig.status === "loading",
          },
        ],
      });
    }
  };

  for (const item of projection.items) {
    if (item.kind === "user") {
      turnNum += 1;
      currentTurnId = item.id;
      const images = item.images ?? [];
      entries.push({
        seq: seq++,
        position: seq - 1,
        turn: turnNum,
        turnId: currentTurnId,
        itemId: item.id,
        kind: "user",
        text: item.text,
        images: images.length
          ? images.map((img) => `data:${img.mimeType};base64,${img.data}`)
          : undefined,
      });
      continue;
    }

    const turnId = activeTurnId && item === projection.items.at(-1) ? activeTurnId : currentTurnId;

    if (item.kind === "thought") {
      const label = extractThoughtFirstLine(item.text);
      entries.push({
        seq: seq++,
        position: seq - 1,
        turnId,
        itemId: item.id,
        kind: "reasoning",
        running: item.streaming,
        values: [
          {
            kind: "reasoning",
            label,
            body: item.text,
            live: item.streaming,
          },
        ],
      });
      continue;
    }

    if (item.kind === "assistant") {
      for (let i = 0; i < item.segments.length; i++) {
        const seg = item.segments[i];
        if (seg.kind === "markdown") {
          if (!seg.text) continue;
          entries.push({
            seq: seq++,
            position: seq - 1,
            turnId,
            itemId: `${item.id}:t:${i}`,
            kind: "final",
            text: seg.text,
            running: item.streaming && i === item.segments.length - 1,
          });
        } else if (seg.kind === "figure") {
          const rawInline = seg.raw;
          if (rawInline) {
            entries.push({
              seq: seq++,
              position: seq - 1,
              turnId,
              itemId: `${item.id}:fig:${i}`,
              kind: "figure",
              text: rawInline,
            });
            continue;
          }
          pushFigureById(`${item.id}:fig:${seg.id ?? i}`, turnId, seg.id, seg.label);
        }
      }
      continue;
    }

    if (item.kind === "tool_call") {
      const running = item.status === "pending" || item.status === "in_progress";
      const failed = item.status === "failed";

      if (item.codeMode) {
        const projected = projectCodeModeValues(item.codeMode, running, failed, item.diffs);
        const isError = projected.entryKind === "error" || failed;
        entries.push({
          seq: seq++,
          position: seq - 1,
          turnId,
          itemId: item.toolCallId,
          kind: projected.entryKind,
          outcome: isError ? "error" : undefined,
          running,
          values: projected.values,
        });
        for (const fig of item.codeMode.figures ?? []) {
          if (embeddedFigureIds.has(fig.id)) continue;
          embeddedFigureIds.add(fig.id);
          pushFigureById(`${item.toolCallId}:fig:${fig.id}`, turnId, fig.id, fig.label);
        }
        continue;
      }

      const values: Value[] = [];
      if (item.mcp) {
        values.push(projectMcpToolValue(item.mcp, item.outputText, running, failed));
      } else if (item.diffs.length) {
        for (const diff of item.diffs) {
          values.push({
            kind: "op",
            verb: "Edit",
            path: diff.path,
            code: diff.diff,
            lang: "diff",
            foldSource: true,
            running,
            failed,
          });
        }
      } else {
        const outText = item.outputText ?? "";
        values.push({
          kind: "op",
          verb: item.toolKind || "tool",
          label: clampLabel(item.title),
          body: outText || undefined,
          tail: outText ? outText.split(/\r?\n/).slice(-8) : undefined,
          running,
          failed,
        });
      }

      entries.push({
        seq: seq++,
        position: seq - 1,
        turnId,
        itemId: item.toolCallId,
        kind: "tool",
        outcome: failed ? "error" : undefined,
        running,
        values,
      });
    }
  }

  return entries;
}
