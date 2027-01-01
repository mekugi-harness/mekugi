import { patchUi } from "./figures/ui/patch";
import { unifiedDiff } from "./diff";
import { appendReply, replyContent, streamingProse } from "./follow-ups";
import { wakeTime } from "./format";
import {
  FIGURE_ID_RE,
  type AcpAvailableCommand,
  type AcpCodeModeOp,
  type AcpConfigOption,
  type AcpContentBlock,
  type AcpHookData,
  type AcpModeState,
  type AcpModelState,
  type AcpPendingPermission,
  type AcpPlanEntry,
  type AcpSessionUpdate,
  type AcpSnapshotItem,
  type AcpToolContent,
  type AcpToolLocation,
} from "./acp-transport";
import {
  analyzeCodeModeScript,
  asJsonRecord,
  classifyShellCommand,
  extractMcpEnvelope,
  formatCommandTail,
  isQuietInspectionVerb,
  parseCodeModeOutput,
  normalizeCodeModeOpPath,
  projectCodeModeValues,
  projectMcpToolValue,
  type AcpCodeModeCell,
  type AcpEmittedFigure,
  type AcpMcpMeta,
} from "./acp-code-mode";
import { parseFigure } from "./figure";
import {
  questionOptions,
  questionReplyAnchorLabel,
  questionReplyAnchorText,
  readQuestionReplies,
} from "./questions";
import { acpCatalogToModels, createAcpProjectionState, type AcpCatalogView } from "./acp-catalog";
import type {
  Entry,
  HookRunSummary,
  Question,
  QuestionCall,
  QuestionOption,
  QuestionReplyAnchorItem,
  QuestionSummary,
  ThreadItem,
  Value,
} from "./protocol";
import { hookRunToEntry, itemToEntry } from "./stream.svelte";

export { acpCatalogToModels, createAcpProjectionState, type AcpCatalogView };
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
      messageId?: string;
      text: string;
      segments: AcpTextSegment[];
      scanFrom?: number;
      generation?: number;
      sequence?: number;
      ui?: AcpSnapshotItem["ui"];
      streaming?: boolean;
    }
  | {
      kind: "thought";
      id: string;
      messageId?: string;
      text: string;
      streaming?: boolean;
    }
  | {
      kind: "hook";
      id: string;
      hook: AcpHookData;
    }
  | {
      kind: "tool_call";
      id: string;
      toolCallId: string;
      title: string;
      toolKind?: string;
      status: AcpToolStatus;
      mekugiItems?: ThreadItem[];
      mekugiOps?: AcpCodeModeOp[];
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
  runtimeFlags?: string[];
  seq: number;
}

const STANDALONE_FIGURE_TAG_RE = /^[ \t]*<MekugiFigure\s+([^>]*?)\/>[ \t]*\r?$/;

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

// Legacy Markdown and raw MCP arguments carry v1 figures, never compiled views.
function isLegacyFigure(raw: string): boolean {
  const parsed = parseFigure(raw);
  return parsed.kind !== "fallback" && (parsed.kind !== "family" || parsed.model.family !== "ui");
}

function isFigureFenceInfo(info: string): boolean {
  return (info.split(/\s+/, 1)[0]?.toLowerCase() ?? "") === "mekugi-figure";
}

export function parseAcpFigureSegments(source: string): AcpTextSegment[] {
  if (!source.includes("<MekugiFigure") && !source.includes("mekugi-figure")) {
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
        if (raw && isLegacyFigure(raw)) {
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
      segments.push({
        kind: "figure",
        id: figureRef.id,
        label: figureRef.label,
      });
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

function extractOutputFromRaw(rawOutput: unknown): {
  stdout?: string;
  stderr?: string;
  exitCode?: number;
  text?: string;
} {
  if (rawOutput === undefined || rawOutput === null) return {};
  if (typeof rawOutput === "string") {
    const parsed = asJsonRecord(rawOutput);
    if (parsed) return extractOutputFromRaw(parsed);
    return { stdout: rawOutput, text: rawOutput };
  }
  const obj = asJsonRecord(rawOutput);
  if (!obj) {
    const text = JSON.stringify(rawOutput, null, 2);
    return { stdout: text, text };
  }

  // Unwrap MCP tool result envelope: { content: [{ type: "text", text }], isError?: boolean }
  if (Array.isArray(obj.content)) {
    const parts: string[] = [];
    for (const block of obj.content) {
      const rec = asJsonRecord(block);
      if (rec?.type === "text" && typeof rec.text === "string") {
        parts.push(rec.text);
      }
    }
    if (parts.length) {
      const joined = parts.join("\n");
      const inner = asJsonRecord(joined);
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
  return {
    path,
    beforePath: oldText == null ? undefined : path,
    afterPath: path,
    diff: unifiedDiff(oldText, newText),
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
      summary: cellId ? `wait(${cellId})` : title || "wait",
    };
  }

  return {
    mode: "exec",
    ...analyzeCodeModeScript(code, title),
    workdir,
    box,
    stdout,
    stderr,
    exitCode,
    durationMs: parsedCodeModeOut.durationMs,
    scriptFailed: parsedCodeModeOut.scriptFailed || undefined,
    errorText: parsedCodeModeOut.errorText,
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

/**
 * Converts server-normalized `bridge/session/snapshot` items into projected
 * items ready for rendering without re-streaming raw ACP history over WS.
 */
export function snapshotItemsToProjectedItems(
  rawItems: readonly AcpSnapshotItem[],
): AcpProjectedItem[] {
  const out: AcpProjectedItem[] = [];
  for (const item of rawItems) {
    switch (item.kind) {
      case "user": {
        const images: AcpUserImage[] = [];
        for (const img of item.images ?? []) {
          if (img.data) {
            images.push({
              data: img.data,
              mimeType: img.mimeType || "image/png",
            });
          }
        }
        out.push({
          kind: "user",
          id: item.id,
          text: item.text ?? "",
          ...(images.length ? { images } : {}),
        });
        break;
      }
      case "assistant": {
        const text = item.text ?? "";
        out.push({
          kind: "assistant",
          id: item.id,
          text,
          segments: parseAcpFigureSegments(text),
          streaming: !!item.streaming,
          generation: item.generation,
          sequence: item.sequence,
          ui: item.ui,
        });
        break;
      }
      case "thought":
        out.push({
          kind: "thought",
          id: item.id,
          text: item.text ?? "",
          streaming: false,
        });
        break;
      case "hook":
        if (item.hook) {
          out.push({
            kind: "hook",
            id: item.id,
            hook: item.hook,
          });
        }
        break;
      case "tool": {
        const toolCallId = item.toolCallId ?? item.id;
        const title = item.title || item.name || "Tool call";
        const toolKind = item.toolKind;
        const status = normalizeToolStatus(item.status, "completed");
        const contentArray = Array.isArray(item.content) ? item.content : undefined;
        const extracted = contentArray ? extractToolContent(contentArray) : { diffs: [] };
        const rawText =
          item.rawOutput !== undefined ? extractOutputFromRaw(item.rawOutput).text : undefined;
        const outputText = extracted.text ?? rawText;
        const mekugiItems =
          Array.isArray(item.mekugiItems) && item.mekugiItems.length ? item.mekugiItems : undefined;
        const mekugiOps =
          !mekugiItems && Array.isArray(item.mekugiOps) && item.mekugiOps.length
            ? item.mekugiOps
            : undefined;
        const codeMode =
          mekugiItems || mekugiOps
            ? undefined
            : detectCodeModeCell(
                title,
                toolKind,
                item.rawInput,
                item.rawOutput,
                extracted.text ?? outputText,
              );
        const mcp =
          mekugiItems || mekugiOps || codeMode ? undefined : detectMcpMeta(title, item.rawInput);
        out.push({
          kind: "tool_call",
          id: item.id,
          toolCallId,
          title,
          toolKind,
          status,
          mekugiItems,
          mekugiOps,
          codeMode,
          mcp,
          rawInput: item.rawInput,
          rawOutput: item.rawOutput,
          outputText,
          diffs: extracted.diffs,
          locations: Array.isArray(item.locations) ? item.locations : [],
        });
        break;
      }
    }
  }
  return out;
}

function formatEditLabel(added: number, removed: number, count: number): string | undefined {
  const hasCounts = added > 0 || removed > 0;
  if (count >= 2) {
    return `${hasCounts ? `+${added} −${removed} · ` : ""}×${count}`;
  }
  return hasCounts ? `+${added} −${removed}` : undefined;
}

function projectCodeModeReceiptOps(
  ops: readonly AcpCodeModeOp[],
  running: boolean,
  failed: boolean,
  codeMode?: AcpCodeModeCell,
): {
  entryKind: "tool" | "error";
  values: Value[];
  figures: AcpEmittedFigure[];
} {
  const values: Value[] = [];
  const figures: AcpEmittedFigure[] = [];
  let hadCmdError = false;

  // Match native Codex code-mode receipts: standalone reads for files mutated
  // in the same cell (e.g. utils.replaceFile / utils.updateJson reading before
  // writing) are suppressed so edit cells do not interleave spurious Read rows.
  const mutatedPaths = new Set<string>();
  for (const op of ops) {
    if (op.kind !== "edit") continue;
    if (op.op !== "copy") mutatedPaths.add(normalizeCodeModeOpPath(op.path));
    if (op.dest) mutatedPaths.add(normalizeCodeModeOpPath(op.dest));
  }

  let lastEdit:
    | {
        value: Value;
        normPath: string;
        added: number;
        removed: number;
        count: number;
        diffs: string[];
      }
    | undefined;

  // Recorded read, edit, and image ops only appear in receipts after succeeding,
  // and each run op carries its own exitCode. Outer cell failure must not
  // retroactively mark earlier succeeded operations as failed.
  for (const op of ops) {
    switch (op.kind) {
      case "read": {
        const normPath = normalizeCodeModeOpPath(op.path);
        if (mutatedPaths.has(normPath)) break;
        const prev = values.at(-1);
        if (
          prev &&
          prev.kind === "reads" &&
          prev.verb === "Read" &&
          prev.reads &&
          !prev.failed &&
          !prev.workdir
        ) {
          if (!prev.reads.some((r) => normalizeCodeModeOpPath(r.path) === normPath)) {
            prev.reads.push({ path: op.path });
          }
        } else {
          lastEdit = undefined;
          values.push({
            kind: "reads",
            verb: "Read",
            reads: [{ path: op.path }],
            running,
            failed: false,
            exitCode: running ? undefined : 0,
          });
        }
        break;
      }
      case "edit": {
        const verb =
          op.op === "delete"
            ? "Delete"
            : op.op === "rename"
              ? "Move"
              : op.op === "copy"
                ? "Copy"
                : op.op === "add" || op.op === "create" || op.op === "mkdir"
                  ? "Create"
                  : "Edit";
        const normPath = normalizeCodeModeOpPath(op.path);
        const added = op.added ?? 0;
        const removed = op.removed ?? 0;
        if (verb === "Edit" && !op.dest && lastEdit && lastEdit.normPath === normPath) {
          lastEdit.added += added;
          lastEdit.removed += removed;
          lastEdit.count += 1;
          if (op.diff) lastEdit.diffs.push(op.diff);
          lastEdit.value.label = formatEditLabel(lastEdit.added, lastEdit.removed, lastEdit.count);
          if (lastEdit.diffs.length) {
            lastEdit.value.code = lastEdit.diffs.join("\n");
            lastEdit.value.lang = "diff";
            lastEdit.value.foldSource = true;
          }
          break;
        }
        const label = formatEditLabel(added, removed, 1);
        const value: Value = {
          kind: "op",
          verb,
          path: op.dest ? `${op.path} => ${op.dest}` : op.path,
          ...(label ? { label } : {}),
          ...(op.diff ? { code: op.diff, lang: "diff", foldSource: true } : {}),
          running,
          failed: false,
        };
        values.push(value);
        if ((verb === "Create" || verb === "Edit") && op.op !== "mkdir" && !op.dest) {
          lastEdit = {
            value,
            normPath,
            added,
            removed,
            count: 1,
            diffs: op.diff ? [op.diff] : [],
          };
        } else {
          lastEdit = undefined;
        }
        break;
      }
      case "run": {
        lastEdit = undefined;
        const cmdFailed = op.exitCode !== undefined && op.exitCode !== 0;
        if (cmdFailed) hadCmdError = true;
        const exitCode = op.exitCode ?? (running ? undefined : 0);
        const steps = classifyShellCommand(op.command, running, op.workdir);
        const quiet =
          steps.length > 0 && !cmdFailed && steps.every((v) => isQuietInspectionVerb(v.verb));
        const result = {
          failed: cmdFailed,
          exitCode,
          ...(!quiet && op.output ? formatCommandTail(op.output) : {}),
        };
        if (!steps.length) {
          values.push({
            kind: "op",
            verb: running ? "Running" : "Ran",
            code: op.command,
            lang: "sh",
            workdir: op.workdir,
            running,
            ...result,
          });
        } else if (steps.length > 1 && !quiet) {
          for (const step of steps) values.push(step);
          values.push({
            kind: "op",
            verb: running ? "Running" : "Ran",
            workdir: op.workdir,
            batchExit: true,
            running,
            ...result,
          });
        } else {
          for (const step of steps) {
            const prev = values.at(-1);
            if (
              !cmdFailed &&
              step.kind === "reads" &&
              step.verb === "Read" &&
              step.reads?.length &&
              prev?.kind === "reads" &&
              prev.verb === "Read" &&
              prev.reads &&
              !prev.failed &&
              prev.workdir === step.workdir
            ) {
              prev.reads.push(...step.reads);
            } else {
              values.push({ ...step, ...result });
            }
          }
        }
        break;
      }
      case "image":
        lastEdit = undefined;
        values.push({
          kind: "reads",
          verb: "View",
          reads: [{ path: op.path }],
          running,
          failed: false,
          exitCode: running ? undefined : 0,
        });
        break;
      case "figure":
        figures.push({ id: op.id, label: op.title || "Figure" });
        break;
    }
  }

  const scriptFailed = Boolean(codeMode?.scriptFailed || codeMode?.errorText);
  if ((failed || scriptFailed) && (scriptFailed || !hadCmdError)) {
    const errTail = codeMode?.errorText ? formatCommandTail(codeMode.errorText) : {};
    values.push({
      kind: "error",
      verb: "Error",
      label: "exec script failed",
      ...(codeMode?.code ? { code: codeMode.code, lang: "javascript" as const } : {}),
      ...(codeMode?.workdir ? { workdir: codeMode.workdir } : {}),
      ...(codeMode?.durationMs !== undefined ? { duration: codeMode.durationMs } : {}),
      failed: true,
      ...errTail,
    });
  }

  const hasError = failed || scriptFailed || hadCmdError;
  return { entryKind: hasError ? "error" : "tool", values, figures };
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
  recover?: () => void,
): AcpProjectionState {
  if (!update || typeof update !== "object") return state;

  switch (update.sessionUpdate) {
    case "agent_message_chunk": {
      const chunk = contentBlockText(update.content);
      if (update.itemId && update.sequence && update.generation) {
        const { itemId, generation, sequence, reset } = update;
        let index = state.items.length - 1;
        while (index >= 0 && state.items[index].id !== itemId) index--;
        const found = state.items[index];
        const old = found?.kind === "assistant" ? found : undefined;
        const current = old?.generation ?? 0;
        if (generation < current || (generation === current && sequence <= (old?.sequence ?? 0)))
          return state;
        // Full replacements start new patch bases. Missing splices can only
        // be recovered from the bridge, not by applying later byte offsets.
        if (
          reset
            ? sequence !== 1
            : sequence !== (old?.sequence ?? 0) + 1 || (old && generation !== current)
        ) {
          recover?.();
          return state;
        }
        const prev = reset ? undefined : old;
        const { text, scanFrom } = appendReply(prev ?? { text: "" }, chunk);
        let missed = false;
        const ui = patchUi(
          update.clear ? undefined : prev?.ui,
          { delta: chunk, ui: update.ui },
          () => {
            missed = true;
          },
        );
        if (missed || (update.ui && ui?.revision !== update.ui.revision)) {
          recover?.();
          return state;
        }
        const item: AcpProjectedItem = {
          kind: "assistant",
          id: itemId,
          generation,
          sequence,
          text,
          scanFrom,
          ui,
          segments: !chunk && prev ? prev.segments : parseAcpFigureSegments(text),
          streaming: !!update.streaming,
        };
        if (!old)
          return {
            ...state,
            seq: state.seq + 1,
            items: [...stopTrailingStreaming(state.items), item],
          };
        const items = state.items.slice();
        items[index] = item;
        return { ...state, items };
      }
      if (!chunk) return state;
      const msgId =
        typeof update.messageId === "string" && update.messageId ? update.messageId : undefined;
      const last = state.items.at(-1);
      if (
        last &&
        last.kind === "assistant" &&
        (!last.messageId || !msgId || last.messageId === msgId)
      ) {
        const { text, scanFrom } = appendReply(last, chunk);
        const next = state.items.slice();
        next[next.length - 1] = {
          ...last,
          messageId: last.messageId ?? msgId,
          text,
          scanFrom,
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
            messageId: msgId,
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
      const mekugiItems =
        Array.isArray(update.mekugiItems) && update.mekugiItems.length
          ? update.mekugiItems
          : existing?.mekugiItems;
      const mekugiOps =
        !mekugiItems && Array.isArray(update.mekugiOps) && update.mekugiOps.length
          ? update.mekugiOps
          : !mekugiItems
            ? existing?.mekugiOps
            : undefined;
      const codeMode =
        mekugiItems || mekugiOps
          ? undefined
          : detectCodeModeCell(
              title,
              toolKind,
              rawInput,
              rawOutput,
              extracted.text ?? existing?.outputText,
            );
      const mcp =
        mekugiItems || mekugiOps || codeMode
          ? undefined
          : (detectMcpMeta(title, rawInput) ?? existing?.mcp);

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
          mekugiItems,
          mekugiOps,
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
            mekugiItems,
            mekugiOps,
            codeMode,
            mcp,
          },
        ],
      };
    }

    case "hook": {
      if (!update.hook) return state;
      const id = update.itemId || `hook-${state.seq + 1}`;
      const existingIndex = state.items.findIndex((item) => item.kind === "hook" && item.id === id);
      if (existingIndex >= 0) {
        const next = state.items.slice();
        next[existingIndex] = { kind: "hook", id, hook: update.hook };
        return { ...state, items: next };
      }
      const seq = state.seq + 1;
      return {
        ...state,
        seq,
        items: [...stopTrailingStreaming(state.items), { kind: "hook", id, hook: update.hook }],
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

export function extractThoughtFirstLine(text: string): string {
  for (const [rawLine] of text.matchAll(/[^\r\n]+/g)) {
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

export interface AcpProjectedTranscript {
  entries: Entry[];
  questions: QuestionCall[];
  latestFollowUp?: Entry;
  hasEarlier: boolean;
}

const KNOWN_HOOK_EVENTS = new Set<HookRunSummary["eventName"]>([
  "preModelRequest",
  "postModelRequest",
  "preToolUse",
  "permissionRequest",
  "postToolUse",
  "preCompact",
  "postCompact",
  "sessionStart",
  "sessionEnd",
  "userPromptSubmit",
  "subagentStart",
  "subagentStop",
  "stop",
  "interrupt",
]);

function normalizeAcpHookEvent(event: string): HookRunSummary["eventName"] {
  const trimmed = event.trim() as HookRunSummary["eventName"];
  if (KNOWN_HOOK_EVENTS.has(trimmed)) return trimmed;
  switch (event.trim().toLowerCase()) {
    case "subagent_stop":
    case "subagent-stop":
      return "subagentStop";
    case "pre_tool_use":
    case "pre-tool-use":
      return "preToolUse";
    case "post_tool_use":
    case "post-tool-use":
      return "postToolUse";
    case "session_start":
    case "session-start":
      return "sessionStart";
    case "user_prompt_submit":
    case "user-prompt-submit":
      return "userPromptSubmit";
    default:
      return "stop";
  }
}

// Old direct MCP tools persisted both arguments and the result. A restored
// call needs its real acknowledgement, not an ID inferred from page order.
function directReceipt(item: Extract<AcpProjectedItem, { kind: "tool_call" }>) {
  if (item.status !== "completed") return;
  const raw = asJsonRecord(item.rawOutput);
  if (raw?.isError === true) return;
  return asJsonRecord(raw?.text) ?? asJsonRecord(item.outputText);
}

function normalizeAcpQuestionOptions(
  rawOptions: unknown,
  questionId: string,
  previewFigures: Record<string, unknown> | undefined,
): QuestionOption[] | undefined {
  if (!Array.isArray(rawOptions) || !rawOptions.length) return undefined;
  const out: QuestionOption[] = [];
  for (let idx = 0; idx < rawOptions.length; idx++) {
    const opt = asJsonRecord(rawOptions[idx]);
    if (!opt || typeof opt.label !== "string" || !opt.label.trim()) continue;
    const frozenFigure = previewFigures?.[`${questionId}:${idx}`];
    let preview: QuestionOption["preview"];
    if (typeof frozenFigure === "string" && frozenFigure) {
      preview = { kind: "figure", figure: frozenFigure };
    } else if (opt.preview_figure && typeof opt.preview_figure === "object") {
      const figObj = opt.preview_figure as Record<string, unknown>;
      const raw = JSON.stringify(
        typeof figObj.version === "number" ? figObj : { version: 1, ...figObj },
      );
      if (isLegacyFigure(raw)) preview = { kind: "figure", figure: raw };
    } else if (typeof opt.preview === "string" && opt.preview.length > 0) {
      preview = { kind: "text", text: opt.preview };
    }
    out.push({
      label: opt.label,
      description: typeof opt.description === "string" ? opt.description : undefined,
      preview,
      recommended: opt.recommended === true,
    });
  }
  return out.length ? out : undefined;
}

type AcpReply = { segments: AcpTextSegment[]; followUps?: Entry["followUps"] };
const settledReplies = new WeakMap<AcpProjectedItem, AcpReply>();

// Each delta replaces its assistant item. Reuse settled replies across transcript
// projections, but always check eligibility and resolve figures against live state.
function projectReply(
  item: Extract<AcpProjectedItem, { kind: "assistant" }>,
  streaming: boolean,
): AcpReply {
  const cached = settledReplies.get(item);
  if (!streaming && cached) return cached;

  // A standalone figure can separate the trailer from all preceding prose.
  // Validate the whole message before splitting the display text into rows.
  const { text, followUps } = streaming
    ? { text: streamingProse(item.text, false, item.scanFrom) }
    : replyContent(item.text, "agy");
  const segments = text === item.text ? item.segments : parseAcpFigureSegments(text ?? "");
  if (followUps && segments.at(-1)?.kind !== "markdown") {
    segments.push({ kind: "markdown", text: "" });
  }
  const reply = { segments, followUps };
  if (!streaming) settledReplies.set(item, reply);
  return reply;
}

export function asyncMessages(item: Extract<AcpProjectedItem, { kind: "tool_call" }>): string[] {
  if (item.mekugiItems) {
    const messages: string[] = [];
    for (const ti of item.mekugiItems) {
      if (
        ti.type === "agentMessage" &&
        ti.delivery === "async" &&
        !ti.questions?.length &&
        ti.text
      ) {
        messages.push(ti.text);
      }
    }
    return messages;
  }
  const message = item.mcp?.args?.message;
  return item.mcp?.tool === "send_message_to_user_async" &&
    directReceipt(item)?.accepted === true &&
    typeof message === "string" &&
    message.trim()
    ? [message.trim().replaceAll("mekugi-view", "mekugi\\-view")]
    : [];
}

export function projectAcpTranscript(
  projection: AcpProjectionState,
  figures: ReadonlyMap<string, AcpFigureLookup> | Record<string, AcpFigureLookup>,
  activeTurnId?: string,
  threadId?: string,
  visibleTail?: number,
  agentKind: "agy" | "acp" = "acp",
): AcpProjectedTranscript {
  const lookupFigure = (id: string): AcpFigureLookup | undefined =>
    figures instanceof Map ? figures.get(id) : (figures as Record<string, AcpFigureLookup>)[id];

  const startIdx =
    visibleTail !== undefined && visibleTail > 0 && projection.items.length > visibleTail
      ? projection.items.length - visibleTail
      : 0;

  // Keep prompt items as turn boundaries, including on replay. Only the
  // transcript distinguishes AGY commands from the user's accompanying text.
  const commands = new Set<string>();
  if (agentKind === "agy") {
    commands.add("compact");
    for (const cmd of projection.availableCommands) commands.add(cmd.name.replace(/^\/+/, ""));
  }
  const entries: Entry[] = [];
  const calls = new Map<string, QuestionCall>();
  const unsettled = new Map<
    string,
    {
      question: Question;
      summary: QuestionSummary;
      entrySeq: number;
      turnId: string;
      itemId: string;
    }
  >();
  let seq = 1;
  let turnNum = 0;
  let currentTurnId: string | undefined;
  let latestFollowUp: Entry | undefined;

  // Determine which assistant reply owns each turn segment's follow-up actions.
  // Hooks (completed or blocked) and post-hook-block work never supersede
  // earlier options unless a later reply provides replacement actions or a
  // user message starts a new turn.
  const turnOfferIndices = new Set<number>();
  const projectedReplies = new Map<number, AcpReply>();
  let latestTurnOfferIdx = -1;
  if (agentKind !== "acp") {
    let segStart = startIdx;
    while (segStart < projection.items.length) {
      if (projection.items[segStart].kind === "user") {
        segStart++;
        continue;
      }
      let segEnd = segStart;
      while (segEnd < projection.items.length && projection.items[segEnd].kind !== "user") {
        segEnd++;
      }
      const isLastTurn = segEnd === projection.items.length;
      let offerIdx = -1;
      let afterHookBlock = false;
      for (let idx = segStart; idx < segEnd; idx++) {
        const it = projection.items[idx];
        if (it.kind === "hook") {
          if (it.hook.status === "blocked") afterHookBlock = true;
        } else if (it.kind === "assistant") {
          const next = projection.items[idx + 1];
          const streaming = !!it.streaming || (!next && !!activeTurnId);
          const reply = projectReply(it, streaming);
          projectedReplies.set(idx, reply);
          if (reply.followUps) {
            offerIdx = idx;
            afterHookBlock = false;
          } else if (!afterHookBlock) {
            offerIdx = -1;
          }
        } else if (it.kind === "tool_call") {
          if (!afterHookBlock) offerIdx = -1;
        }
      }
      if (offerIdx >= 0) {
        turnOfferIndices.add(offerIdx);
        if (isLastTurn && !activeTurnId) latestTurnOfferIdx = offerIdx;
      }
      segStart = segEnd;
    }
  }

  const embeddedFigureIds = new Set<string>();
  for (let idx = startIdx; idx < projection.items.length; idx++) {
    const item = projection.items[idx];
    if (item.kind === "assistant") {
      for (const seg of item.segments) {
        if (seg.kind === "figure" && seg.id) embeddedFigureIds.add(seg.id);
      }
    } else if (item.kind === "tool_call") {
      for (const message of asyncMessages(item)) {
        for (const seg of parseAcpFigureSegments(message)) {
          if (seg.kind === "figure" && seg.id) embeddedFigureIds.add(seg.id);
        }
      }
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

  const pushMessage = (itemId: string, turnId: string, message: string, running: boolean) => {
    const segs = parseAcpFigureSegments(message);
    for (let i = 0; i < segs.length; i++) {
      const seg = segs[i];
      if (seg.kind === "markdown") {
        if (!seg.text) continue;
        entries.push({
          seq: seq++,
          position: seq - 1,
          turnId,
          itemId: `${itemId}:msg:${i}`,
          kind: "final",
          text: seg.text,
          running,
        });
      } else if (seg.kind === "figure") {
        if (seg.raw) {
          entries.push({
            seq: seq++,
            position: seq - 1,
            turnId,
            itemId: `${itemId}:fig:${i}`,
            kind: "figure",
            text: seg.raw,
          });
        } else {
          pushFigureById(`${itemId}:fig:${seg.id ?? i}`, turnId, seg.id, seg.label);
        }
      }
    }
  };

  const ask = (
    itemId: string,
    turnId: string,
    questions: Question[],
    hidden: boolean,
    body?: string,
  ) => {
    const summaries = questions.map((question, i) => {
      const text = i === 0 && body ? body + "\n\n" + question.question : undefined;
      // Keep one interactive copy. Only the picker can show a paged-out body.
      if (hidden && text) question.text = text;
      const summary = { header: question.header, question: question.question, text };
      unsettled.set(question.id, { question, summary, entrySeq: hidden ? 0 : seq, turnId, itemId });
      return summary;
    });
    calls.set(itemId, {
      id: `async:${itemId}`,
      threadId: threadId ?? "acp",
      blocking: false,
      questions,
    });
    if (!hidden)
      entries.push({
        seq: seq++,
        position: seq - 1,
        turnId,
        itemId,
        kind: "question",
        running: false,
        values: [{ kind: "question", verb: "Ask", questions: summaries }],
      });
  };

  for (let itemIdx = 0; itemIdx < projection.items.length; itemIdx++) {
    const item = projection.items[itemIdx];
    const hidden = itemIdx < startIdx;

    if (item.kind === "user") {
      turnNum += 1;
      currentTurnId = item.id;
      const images = item.images ?? [];
      const replies = readQuestionReplies([{ type: "text", text: item.text, text_elements: [] }]);
      if (replies?.length) {
        const matched: QuestionReplyAnchorItem[] = [];
        let anchorTarget: { turnId: string; itemId: string; seq: number } | undefined;
        const unmatched: QuestionSummary[] = [];
        for (const reply of replies) {
          const targetId = "id" in reply ? reply.id : undefined;
          const pending = targetId ? unsettled.get(targetId) : undefined;
          if (!pending) {
            const answerText =
              "choice" in reply
                ? `Option ${reply.choice}${reply.note ? `: ${reply.note}` : ""}`
                : "skipped" in reply
                  ? undefined
                  : reply.other;
            unmatched.push({
              question: "id" in reply ? reply.id : (reply.question ?? "Question"),
              answer: answerText,
              skipped: "skipped" in reply ? true : undefined,
            });
            continue;
          }
          const optionLabel =
            "choice" in reply
              ? pending.question.options?.[reply.choice - 1]?.label || `Option ${reply.choice}`
              : undefined;
          const answerText =
            "choice" in reply
              ? reply.note
                ? `${optionLabel}: ${reply.note}`
                : optionLabel
              : "skipped" in reply
                ? undefined
                : reply.other;
          pending.summary.answer = answerText;
          pending.summary.skipped = "skipped" in reply ? true : undefined;
          unsettled.delete(targetId!);
          anchorTarget ??= {
            turnId: pending.turnId,
            itemId: pending.itemId,
            seq: pending.entrySeq,
          };
          matched.push({
            label: questionReplyAnchorLabel(pending.question.question, pending.question.header),
            answer: answerText,
            skipped: "skipped" in reply ? true : undefined,
          });
        }
        if (hidden) continue;
        if (matched.length && anchorTarget) {
          entries.push({
            seq: seq++,
            position: seq - 1,
            turn: turnNum,
            turnId: currentTurnId,
            itemId: item.id,
            kind: "question_reply",
            text: questionReplyAnchorText(matched),
            questionReply: {
              targetTurnId: anchorTarget.turnId,
              targetItemId: anchorTarget.itemId,
              targetSeq: anchorTarget.seq,
              items: matched,
            },
          });
          continue;
        }
        if (unmatched.length) {
          entries.push({
            seq: seq++,
            position: seq - 1,
            turn: turnNum,
            turnId: currentTurnId,
            itemId: item.id,
            kind: "question",
            values: [{ kind: "question", verb: "Answer", questions: unmatched }],
          });
          continue;
        }
      }
      if (hidden) continue;
      let text = item.text;
      const match = commands.size && /^\/(\S+)(?:\s+|$)/.exec(text);
      if (match && commands.has(match[1])) {
        const name = match[1];
        text = text.slice(match[0].length);
        const running = item.id === activeTurnId;
        const compact = name === "compact";
        const label = compact
          ? running
            ? "Compacting context"
            : "Context compaction"
          : running
            ? `Running /${name}`
            : `/${name}`;
        entries.push({
          seq: seq++,
          position: seq - 1,
          turnId: currentTurnId,
          itemId: text || images.length ? `${item.id}:command` : item.id,
          kind: compact ? "compaction" : "system",
          text: label,
          running,
          values: compact ? [{ kind: "compaction", label }] : undefined,
        });
        if (!text && !images.length) continue;
      }
      entries.push({
        seq: seq++,
        position: seq - 1,
        turn: turnNum,
        turnId: currentTurnId,
        itemId: item.id,
        kind: "user",
        text,
        images: images.length
          ? images.map((img) => `data:${img.mimeType};base64,${img.data}`)
          : undefined,
      });
      continue;
    }

    const turnId = currentTurnId ?? activeTurnId ?? "acp-turn-0";

    // Receipts can mix ordinary work and multiple async calls. Register
    // pending questions even outside the visible transcript window.
    if (item.kind === "tool_call" && item.mekugiItems?.length) {
      for (const [idx, ti] of item.mekugiItems.entries()) {
        const itemId = `${item.toolCallId}:${ti.id || idx}`;
        if (ti.type === "agentMessage" && ti.delivery === "async") {
          if (ti.questions?.length) {
            ask(
              itemId,
              turnId,
              ti.questions.map((q) => ({
                id: q.id,
                header: q.header ?? undefined,
                question: q.question,
                options: questionOptions(q.options),
              })),
              hidden,
              ti.text,
            );
          } else if (!hidden && ti.text) pushMessage(itemId, turnId, ti.text, false);
          continue;
        }
        if (hidden) continue;
        if (
          ti.type === "functionCallOutput" &&
          ti.namespace === "functions" &&
          ti.name === "figure" &&
          ti.id.startsWith("code-mode-figure:")
        ) {
          const figId = ti.id.slice("code-mode-figure:".length);
          if (embeddedFigureIds.has(figId)) continue;
          embeddedFigureIds.add(figId);
        }
        const projected = itemToEntry(ti, seq, seq, turnId);
        if (!projected) continue;
        seq++;
        entries.push({ ...projected, agent: undefined, content: undefined, itemId });
      }
      continue;
    }
    if (item.kind === "tool_call" && item.mcp?.tool === "request_user_input_async") {
      const receipt = directReceipt(item);
      const ids = receipt?.ids;
      const raw = item.mcp.args?.questions;
      if (
        Array.isArray(raw) &&
        raw.length &&
        Array.isArray(ids) &&
        ids.length === raw.length &&
        ids.every((id) => typeof id === "string" && /^q[1-9]\d*$/.test(id)) &&
        new Set(ids).size === ids.length
      ) {
        const previews = asJsonRecord(receipt?.preview_figures);
        const questions: Question[] = [];
        for (const [idx, arg] of raw.entries()) {
          const q = asJsonRecord(arg);
          if (!q || typeof q.question !== "string" || !q.question.trim()) break;
          const id = ids[idx];
          questions.push({
            id,
            header: typeof q.header === "string" ? q.header : undefined,
            question: q.question,
            options: normalizeAcpQuestionOptions(q.options, id, previews),
          });
        }
        if (questions.length === ids.length) {
          ask(item.toolCallId, turnId, questions, hidden);
          continue;
        }
      }
    }
    if (hidden) continue;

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

    if (item.kind === "hook") {
      const { hook } = item;
      const eventName = normalizeAcpHookEvent(hook.event);
      const body = hook.text?.trim() ?? "";
      const observedMs =
        typeof hook.observedAt === "number" &&
        Number.isFinite(hook.observedAt) &&
        hook.observedAt > 0
          ? BigInt(Math.trunc(hook.observedAt))
          : 0n;
      const run: HookRunSummary = {
        id: item.id,
        eventName,
        handlerType: "command",
        executionMode: "sync",
        scope: eventName === "sessionStart" ? "thread" : "turn",
        sourcePath: hook.sourcePath ?? "",
        source: "user",
        displayOrder: 0n,
        status: hook.status,
        statusMessage: hook.statusMessage ?? null,
        command: hook.command ?? null,
        startedAt: observedMs,
        completedAt: hook.status === "running" ? null : observedMs > 0n ? observedMs : null,
        durationMs: null,
        entries: body
          ? [{ kind: hook.status === "blocked" ? "feedback" : "context", text: body }]
          : [],
      };
      const entrySeq = seq++;
      entries.push({
        ...hookRunToEntry(run, entrySeq, turnId, "/root"),
        position: entrySeq - 1,
        itemId: item.id,
      });
      continue;
    }

    if (item.kind === "assistant") {
      const next = projection.items[itemIdx + 1];
      const { segments, followUps: actions }: AcpReply =
        projectedReplies.get(itemIdx) ??
        (agentKind !== "acp"
          ? projectReply(item, !!item.streaming || (!next && !!activeTurnId))
          : item);
      const followUps = turnOfferIndices.has(itemIdx) ? actions : undefined;
      const parts: AcpTextSegment[] =
        item.ui && segments.at(-1)?.kind !== "markdown"
          ? [...segments, { kind: "markdown", text: "" }]
          : segments;
      for (let i = 0; i < parts.length; i++) {
        const seg = parts[i];
        if (seg.kind === "markdown") {
          const tail = i === parts.length - 1;
          if (!seg.text && !(tail && (followUps || item.ui))) continue;
          const entry: Entry = {
            seq: seq++,
            position: seq - 1,
            turnId,
            // Keep controls mounted across patches, not across replacements.
            itemId: `${item.id}:t:${i}${item.generation ? ":" + item.generation : ""}`,
            kind: "final",
            text: seg.text,
            ...(tail && item.ui ? { ui: item.ui } : {}),
            followUps: tail ? followUps : undefined,
            running: item.streaming && tail,
          };
          if (tail && followUps && itemIdx === latestTurnOfferIdx) {
            latestFollowUp = entry;
          }
          entries.push(entry);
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

      const [message] = asyncMessages(item);
      if (message) {
        pushMessage(item.toolCallId, turnId, message, running);
        continue;
      }

      if (
        !failed &&
        (item.mcp?.tool === "schedule_wakeup" ||
          item.mcp?.tool === "scheduled_wakeup" ||
          item.title === "MCP Tool schedule_wakeup" ||
          item.title === "MCP Tool scheduled_wakeup")
      ) {
        const scheduled =
          item.mcp?.tool === "schedule_wakeup" || item.title === "MCP Tool schedule_wakeup";
        let receipt: Record<string, unknown> | undefined;
        if (item.outputText) {
          try {
            let parsed: unknown = JSON.parse(item.outputText);
            if (
              parsed &&
              typeof parsed === "object" &&
              !Array.isArray(parsed) &&
              typeof (parsed as Record<string, unknown>).text === "string"
            ) {
              parsed = JSON.parse((parsed as Record<string, unknown>).text as string);
            }
            if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
              receipt = parsed as Record<string, unknown>;
            }
          } catch {
            // Fall back to rawInput below if output isn't JSON yet.
          }
        }
        const rawAt =
          typeof receipt?.at === "string"
            ? receipt.at
            : typeof item.mcp?.args?.at === "string"
              ? item.mcp.args.at
              : undefined;
        const at = rawAt ? Date.parse(rawAt) : Number.NaN;
        const reason =
          typeof receipt?.reason === "string"
            ? receipt.reason.trim()
            : typeof item.mcp?.args?.reason === "string"
              ? item.mcp.args.reason.trim()
              : "";
        if (Number.isFinite(at)) {
          entries.push({
            seq: seq++,
            position: seq - 1,
            turnId,
            itemId: item.toolCallId,
            kind: "tool",
            running: running || undefined,
            values: [
              {
                kind: "op",
                verb: scheduled ? "Schedule" : "Resume",
                label: `${scheduled ? "Wake-up scheduled for" : "Woke up at"} ${wakeTime(at)}${reason ? " · " + reason : ""}`,
              },
            ],
          });
          continue;
        }
      }

      if (
        !failed &&
        (item.mcp?.tool === "switch_project" || item.title === "MCP Tool switch_project")
      ) {
        let out = item.outputText?.trim() ?? "";
        if (out.startsWith("{")) {
          try {
            const parsed = JSON.parse(out) as Record<string, unknown>;
            if (typeof parsed?.text === "string") out = parsed.text.trim();
          } catch {
            // Use raw text as-is.
          }
        }
        const switchedCwd = out.startsWith("Project:")
          ? out.slice("Project:".length).trim()
          : typeof item.mcp?.args?.cwd === "string"
            ? item.mcp.args.cwd.trim()
            : "";
        if (switchedCwd) {
          entries.push({
            seq: seq++,
            position: seq - 1,
            turnId,
            itemId: item.toolCallId,
            kind: "tool",
            running: running || undefined,
            values: [
              {
                kind: "op",
                verb: "Switch",
                label: switchedCwd,
              },
            ],
          });
          continue;
        }
      }

      if (item.mekugiOps?.length) {
        const projected = projectCodeModeReceiptOps(item.mekugiOps, running, failed, item.codeMode);
        if (projected.values.length) {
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
        }
        for (const fig of projected.figures) {
          if (embeddedFigureIds.has(fig.id)) continue;
          embeddedFigureIds.add(fig.id);
          pushFigureById(`${item.toolCallId}:fig:${fig.id}`, turnId, fig.id, fig.label);
        }
        continue;
      }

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
        const kindLower = (item.toolKind ?? "").toLowerCase();
        const titleTrim = item.title.trim();

        if (kindLower === "read") {
          const readPath = titleTrim.replace(/^File\s+/i, "").trim();
          values.push({
            kind: "reads",
            verb: "Read",
            reads: readPath ? [{ path: readPath }] : undefined,
            label: readPath ? undefined : clampLabel(titleTrim),
            running,
            failed,
            exitCode: running || failed ? undefined : 0,
            ...(failed && outText ? formatCommandTail(outText) : {}),
          });
        } else if (kindLower === "search") {
          values.push({
            kind: "op",
            verb: "Search",
            search: titleTrim ? { query: titleTrim, targets: [] } : undefined,
            running,
            failed,
            exitCode: running || failed ? undefined : 0,
            ...(failed && outText ? formatCommandTail(outText) : {}),
          });
        } else if (kindLower === "execute" || kindLower === "exec") {
          const steps = classifyShellCommand(titleTrim, running);
          if (steps.length === 1) {
            const v = steps[0];
            const tailFields =
              failed || (v.verb === "Ran" && outText) ? formatCommandTail(outText) : {};
            values.push({
              ...v,
              failed,
              exitCode: running || failed ? undefined : 0,
              ...tailFields,
            });
          } else if (steps.length > 1) {
            for (const step of steps) values.push(step);
            const quiet = !failed && steps.every((v) => isQuietInspectionVerb(v.verb));
            const tailFields = !quiet && outText ? formatCommandTail(outText) : {};
            values.push({
              kind: "op",
              verb: running ? "Running" : "Ran",
              batchExit: true,
              running,
              failed,
              exitCode: running || failed ? undefined : 0,
              ...tailFields,
            });
          } else {
            values.push({
              kind: "op",
              verb: running ? "Running" : "Ran",
              code: titleTrim || undefined,
              lang: titleTrim ? "bash" : undefined,
              running,
              failed,
              exitCode: running || failed ? undefined : 0,
              ...(outText ? formatCommandTail(outText) : {}),
            });
          }
        } else {
          values.push({
            kind: "op",
            verb: item.toolKind || "Call",
            label: clampLabel(item.title),
            body: outText || undefined,
            running,
            failed,
            exitCode: running || failed ? undefined : 0,
            ...(outText ? formatCommandTail(outText) : {}),
          });
        }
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

  const questions = [...calls.values()].flatMap((call) => {
    const remaining = call.questions.filter((q) => unsettled.has(q.id));
    return remaining.length ? [{ ...call, questions: remaining }] : [];
  });
  return { entries, questions, latestFollowUp, hasEarlier: startIdx > 0 };
}
