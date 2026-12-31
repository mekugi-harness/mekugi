import { untrack } from "svelte";
import { EditReceipts, editReceipt, type Receipt } from "./edit-receipts";
import { commandValues, resolveCommandPath } from "./command";
import { GEMINI_WEB } from "./protocol";
import { appendReply, replyContent, streamingProse } from "./follow-ups";
import { patchUi } from "./figures/ui/patch";
import { reasoningTitle } from "./kinds";
import { itemApproval } from "./protocol";
import type { RequestId } from "@codex-protocol/RequestId";
import { roleColor } from "./agents";
import { contextResetLabel, duration, wakeTime } from "./format";
import {
  formatPathReference,
  selectionAppendix,
  skillOffset,
  textUploadFrames,
  type InitialInput,
} from "./attachments";
import {
  provisionalTitle,
  threadStatusToStatus,
  type Machine,
  type UnreadPosition,
} from "./hub.svelte";

function approvalPolicyValue(policy: AskForApproval | null | undefined): string | null {
  if (typeof policy === "string") return policy;
  if (policy && typeof policy === "object") return "granular";
  return null;
}
import { errorText, TransportError, type Connection } from "./transport";
import {
  questionOptions,
  questionReplyAnchorLabel,
  questionReplyAnchorText,
  questionReplySummary,
  readQuestionReplies,
  type LegacyQuestionReply,
  type StoredQuestionReply,
} from "./questions";
import type {
  ActivityApproval,
  Agent,
  AgentIdentity,
  AgentState,
  AskForApproval,
  BackgroundTerminal,
  BackgroundTerminalsPage,
  ContentReference,
  ContentResourceResponse,
  DeliveryState,
  Entry,
  FileUpdateChange,
  HookRunSummary,
  Input,
  ItemApproval,
  Preview,
  Question,
  QuestionCall,
  QuestionReplyAnchorItem,
  QuestionSummary,
  ReviewPage,
  ReviewFile,
  ReviewedFile,
  Roster,
  SavedReview,
  ServerNotification,
  ServerRequest,
  Session,
  Status,
  Thread,
  ThreadChangeFileDiff,
  ThreadChangesReadResponse,
  ThreadItem,
  ThreadListResponse,
  ThreadReadResponse,
  ThreadResumeResponse,
  ThreadStatus,
  ThreadTokenUsage,
  TextSpan,
  Turn,
  TurnsPage,
  UserInput,
  Value,
} from "./protocol";

function formatJsonCode(value: unknown): string | undefined {
  if (value === undefined || value === null) return undefined;
  if (typeof value === "string") return value.trim() ? value : undefined;
  try {
    const serialized = JSON.stringify(value, null, 2);
    return serialized && serialized !== "{}" && serialized !== "[]" ? serialized : undefined;
  } catch {
    return undefined;
  }
}

function linesOf(text: string | undefined): string[] | undefined {
  if (!text) return undefined;
  const trimmed = text.replace(/\n$/, "");
  return trimmed ? trimmed.split("\n") : undefined;
}

const recentTurns = { sortDirection: "desc", limit: 5, itemsView: "full" } as const;
const earlierTurns = { ...recentTurns, limit: 20 } as const;
const transcriptPageSize = 40;

function extractMcpTail(
  result: { content?: unknown[]; structuredContent?: unknown } | null | undefined,
  error: { message: string } | null | undefined,
): string[] | undefined {
  if (error?.message) return linesOf(error.message);
  if (!result) return undefined;
  const parts: string[] = [];
  for (const entry of result.content ?? []) {
    if (entry && typeof entry === "object" && "text" in entry && typeof entry.text === "string") {
      parts.push(entry.text);
    }
  }
  if (parts.length) return linesOf(parts.join("\n"));
  if (result.structuredContent !== undefined && result.structuredContent !== null) {
    return linesOf(formatJsonCode(result.structuredContent));
  }
  return undefined;
}

export function mcpToolEnvelope(item: Extract<ThreadItem, { type: "mcpToolCall" }>): string {
  return JSON.stringify(
    {
      arguments: item.arguments,
      ...(item.result == null ? {} : { result: item.result }),
      ...(item.error == null ? {} : { error: item.error }),
    },
    null,
    2,
  );
}

const inlineAudio = /^data:audio\/(?:aac|flac|mp4|mpeg|ogg|wav|wave|webm|x-wav);base64,/i;

function countDiffLines(
  diff: string | undefined,
  kind: string,
): { added: number; removed: number } {
  if (!diff) return { added: 0, removed: 0 };
  let added = 0;
  let removed = 0;
  const lines = diff.replace(/\n$/, "").split("\n");
  const nonEmpty = lines.length > 0 && !(lines.length === 1 && lines[0] === "");
  const hasUnifiedHeader = lines.some(
    (line) => line.startsWith("+++") || line.startsWith("---") || line.startsWith("@@"),
  );
  if ((kind === "add" || kind === "delete") && !hasUnifiedHeader) {
    if (!nonEmpty) return { added: 0, removed: 0 };
    return kind === "add"
      ? { added: lines.length, removed: 0 }
      : { added: 0, removed: lines.length };
  }
  for (const line of lines) {
    if (line.startsWith("+++") || line.startsWith("---") || line.startsWith("@@")) {
      continue;
    }
    if (line.startsWith("+")) {
      added++;
    } else if (line.startsWith("-")) {
      removed++;
    }
  }
  return { added, removed };
}

export type { Connection } from "./transport";

interface Feed {
  attachment?: string;
  order: number[];
  entries: Record<number, Entry>;
  questions: QuestionCall[];
  latestFollowUp?: Entry;
  revision?: number;
}

interface Gone {
  status: number;
  text: string;
}

const empty: Feed = { order: [], entries: {}, questions: [] };
const encoder = new TextEncoder();
const decoder = new TextDecoder();

function threadStatusToAgentState(status: ThreadStatus): AgentState {
  switch (status.type) {
    case "active":
      return status.activeFlags.includes("waitingOnApproval") ||
        status.activeFlags.includes("waitingOnUserInput")
        ? "waiting"
        : "working";
    case "systemError":
      return "error";
    case "idle":
      return "idle";
    case "notLoaded":
      return "done";
  }
}

type ProjectedEntry = Entry & { questionReplies?: StoredQuestionReply[] };

function userMessageImages(content: UserInput[]): string[] {
  return content.flatMap((input) => {
    if (input.type === "localImage") return [input.path];
    if (input.type === "image" && "url" in input) return [input.url];
    return [];
  });
}

const lineRangeSuffix = /^#L\d+(?:-L?\d+)?(?:,L\d+(?:-L?\d+)?)*$/;

function isStandalonePathReference(text: string): boolean {
  const trimmed = text.trim();
  if (!trimmed.startsWith("@") || trimmed.length < 2 || trimmed.startsWith("@@")) return false;
  if (trimmed[1] === "'") {
    const end = trimmed.indexOf("'", 2);
    if (end <= 2) return false;
    const body = trimmed.slice(2, end);
    if (/[\r\n]/.test(body)) return false;
    const suffix = trimmed.slice(end + 1);
    return suffix === "" || lineRangeSuffix.test(suffix);
  }
  if (trimmed[1] === '"') {
    const body = trimmed.slice(1);
    let escaped = false;
    for (let i = 1; i < body.length; i++) {
      if (escaped) {
        escaped = false;
        continue;
      }
      if (body[i] === "\\") {
        escaped = true;
        continue;
      }
      if (body[i] === '"') {
        try {
          JSON.parse(body.slice(0, i + 1));
        } catch {
          return false;
        }
        const suffix = body.slice(i + 1);
        return suffix === "" || lineRangeSuffix.test(suffix);
      }
    }
    return false;
  }
  return !/\s/.test(trimmed);
}

const SPILLED_PREVIEW_MAX_CHARS = 120;

function formatSpilledMeta(bytes: number, lines: number): string {
  const sizeLabel =
    bytes < 1024
      ? `${bytes} B`
      : bytes < 1024 * 1024
        ? `${(bytes / 1024).toFixed(1)} KB`
        : `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  const lineLabel = lines === 1 ? "1 line" : `${lines} lines`;
  return `${sizeLabel} · ${lineLabel}`;
}

function summarizeSpilledUserMessage(content: UserInput[]): Entry["spilled"] {
  const textParts: string[] = [];
  const previewParts: string[] = [];
  for (const input of content) {
    if (input.type !== "text" || !input.text) continue;
    textParts.push(input.text);
    if (!input.text.startsWith(selectionAppendix) && !textUploadFrames(input.text).length) {
      previewParts.push(input.text);
    }
  }
  const fullText = textParts.join("\n");
  if (!fullText) return undefined;
  const bytes = encoder.encode(fullText).length;
  const trimmed = fullText.endsWith("\n") ? fullText.slice(0, -1) : fullText;
  const lines = trimmed.split("\n").length;
  const collapsed = (previewParts.length ? previewParts.join(" ") : fullText)
    .replace(/\s+/g, " ")
    .trim();
  const chars = [...collapsed];
  const preview =
    chars.length <= SPILLED_PREVIEW_MAX_CHARS
      ? collapsed
      : `${chars.slice(0, SPILLED_PREVIEW_MAX_CHARS).join("").trimEnd()}…`;
  return {
    preview,
    bytes,
    lines,
    meta: formatSpilledMeta(bytes, lines),
  };
}

function projectSpilledUserMessage(
  spilledPath: string,
  content: UserInput[],
  images: string[],
): { text: string; spans: TextSpan[] } {
  const skillLabels = new Set<string>();
  let imagesRemaining = 0;
  for (const input of content) {
    if (input.type === "localImage" || input.type === "image") imagesRemaining++;
    else if (input.type === "skill") skillLabels.add(`$${input.name}`);
  }

  const tokens: string[] = [];
  const spans: TextSpan[] = [];
  let offset = 0;
  const emit = (token: string, Kind: number) => {
    if (!token) return;
    if (tokens.length > 0) offset += 1;
    const len = encoder.encode(token).length;
    spans.push({ Start: offset, End: offset + len, Kind });
    tokens.push(token);
    offset += len;
  };

  emit(formatPathReference(spilledPath), 1);

  const emittedSkills = new Set<string>();
  let markedImages = 0;
  for (const input of content) {
    if (input.type === "text") {
      if (input.text.startsWith(selectionAppendix) || textUploadFrames(input.text).length) continue;
      const elements = input.text_elements ?? [];
      if (elements.length) {
        const bytes = encoder.encode(input.text);
        // ES2022 has no toSorted; sorted is a fresh array.
        // oxlint-disable-next-line unicorn/no-array-sort
        const sorted = [...elements].sort((a, b) => a.byteRange.start - b.byteRange.start);
        let prevEnd = 0;
        for (const element of sorted) {
          const { start, end } = element.byteRange;
          const label = element.placeholder;
          if (
            !label ||
            start < prevEnd ||
            end <= start ||
            end > bytes.length ||
            decoder.decode(bytes.subarray(start, end)) !== label
          )
            continue;
          prevEnd = end;
          if (label.startsWith("[Selected ")) {
            emit(label, 2);
          } else if (
            markedImages < imagesRemaining &&
            label.startsWith("[Image ") &&
            label.endsWith("]")
          ) {
            markedImages++;
            emit(label, 0);
          } else if (skillLabels.has(label) && !emittedSkills.has(label)) {
            emittedSkills.add(label);
            emit(label, 1);
          } else if (label.startsWith("@")) {
            emit(label, 1);
          }
        }
      } else if (isStandalonePathReference(input.text)) {
        emit(input.text.trim(), 1);
      }
    } else if (input.type === "skill") {
      const label = `$${input.name}`;
      if (!emittedSkills.has(label)) {
        emittedSkills.add(label);
        emit(label, 1);
      }
    } else if (input.type === "mention") {
      emit(`@${input.name}`, 1);
    }
  }
  for (let i = markedImages; i < images.length; i++) {
    emit(`[Image ${i + 1}]`, 0);
  }
  return { text: tokens.join(" "), spans };
}

function sourceValue(
  reference: string,
  diagnostic?: string | null,
  success = diagnostic == null,
): Value {
  return {
    kind: "op",
    verb: success ? "Attached" : "Not attached",
    label: diagnostic ? `${reference} · ${diagnostic}` : reference,
    failed: !success,
  };
}

export function itemToEntry(
  item: ThreadItem & { scanFrom?: number },
  seq: number,
  turnIndex: number,
  turnId: string,
  agent = "/root",
  live = false,
  threadId?: string,
  modelProvider?: string,
): ProjectedEntry | undefined {
  const base: Entry = {
    seq,
    position: seq,
    itemId: item.id,
    turnId,
    agent,
    observed: item.startedAtMs ?? undefined,
    content: { turnId, itemId: item.id },
  };
  switch (item.type) {
    case "userMessage": {
      const questionReplies = readQuestionReplies(item.content);
      const images = userMessageImages(item.content);
      if (questionReplies) {
        return {
          ...base,
          kind: "question_reply",
          text: questionReplySummary(questionReplies),
          questionReplies,
          images,
        };
      }
      if (item.spilledPath) {
        const projected = projectSpilledUserMessage(item.spilledPath, item.content, images);
        const spilled = summarizeSpilledUserMessage(item.content);
        return {
          ...base,
          kind: "user",
          turn: turnIndex,
          text: projected.text,
          ...(projected.spans.length ? { spans: projected.spans } : {}),
          ...(spilled ? { spilled } : {}),
          images: images.length ? images : undefined,
        };
      }
      const parts: string[] = [];
      const spans: TextSpan[] = [];
      let upload = false;
      let offset = 0;
      for (const input of item.content) {
        if (input.type === "text") {
          const bytes = encoder.encode(input.text);
          let lastSelection = -1;
          for (const element of input.text_elements ?? []) {
            const { start, end } = element.byteRange;
            const label = element.placeholder;
            if (!label || decoder.decode(bytes.subarray(start, end)) !== label) continue;
            const reference = label.startsWith("[Selected ");
            const kind = reference ? 2 : label.startsWith("[Image ") ? 0 : 1;
            spans.push({ Start: offset + start, End: offset + end, Kind: kind });
            if (reference) lastSelection = Math.max(lastSelection, end);
          }
          if (input.text.startsWith(selectionAppendix) && spans.some((span) => span.Kind === 2))
            continue;
          if (textUploadFrames(input.text).length) {
            upload = true;
            continue;
          }
          const tail = lastSelection < 0 ? "" : decoder.decode(bytes.subarray(lastSelection));
          const appendix = tail.indexOf(selectionAppendix);
          const display =
            appendix < 0
              ? input.text
              : decoder.decode(bytes.subarray(0, lastSelection)) +
                tail.slice(0, appendix).trimEnd();
          parts.push(display);
          offset += encoder.encode(display).length + 1;
        } else if (input.type === "skill" || input.type === "mention") {
          const display = `${input.type === "skill" ? "$" : "@"}${input.name}`;
          if (
            input.type === "skill" &&
            parts.some((text) => skillOffset(text, display) !== undefined)
          )
            continue;
          parts.push(display);
          offset += encoder.encode(display).length + 1;
        }
      }
      for (let i = spans.filter((span) => span.Kind === 0).length; i < images.length; i++) {
        const label = `[Image ${i + 1}]`;
        parts.push(label);
        spans.push({ Start: offset, End: offset + label.length, Kind: 0 });
        offset += label.length + 1;
      }
      return {
        ...base,
        kind: "user",
        // A plain prompt is already shown in full. Only expose its retained
        // content when the bubble carries a preview or omitted an upload.
        content: upload || spans.length || images.length ? base.content : undefined,
        turn: turnIndex,
        text: parts.join("\n"),
        ...(spans.length ? { spans } : {}),
        images: images.length ? images : undefined,
      };
    }
    case "agentMessage":
      if (item.delivery === "async" && item.questions?.length) {
        // Native delivery keeps display blocks above the batch, separate
        // from the plain strings used to identify and answer questions.
        const first = item.questions[0].question;
        const end = item.text.startsWith("```mekugi-view\n")
          ? item.text.indexOf("\n\n" + first)
          : -1;
        const prefix = end < 0 ? "" : item.text.slice(0, end + 2);
        return {
          ...base,
          kind: "question",
          values: [
            {
              kind: "question",
              verb: "Question",
              questions: item.questions.map(({ header, question }, index) => ({
                header: header ?? undefined,
                question,
                text: index === 0 && prefix ? prefix + question : undefined,
              })),
            },
          ],
        };
      }
      return {
        ...base,
        kind: "assistant",
        ...(live && item.ui ? { ui: item.ui } : {}),
        text:
          live && !item.delivery
            ? streamingProse(item.text, modelProvider === GEMINI_WEB, item.scanFrom)
            : item.text,
        running: live || undefined,
      };
    case "functionCallOutput": {
      if (
        item.namespace === "context" &&
        (item.name === "attachments" || item.name === "preload")
      ) {
        return {
          ...base,
          kind: "attachments",
          values: item.sourceReceipts?.length
            ? item.sourceReceipts.map(({ reference, diagnostic }) =>
                sourceValue(reference, diagnostic),
              )
            : [{ kind: "op", verb: "Attachment unavailable", failed: true }],
        };
      }
      if (
        item.namespace === "functions" &&
        item.name === "figure" &&
        item.id.startsWith("code-mode-figure:")
      ) {
        return {
          ...base,
          kind: "figure",
          text: typeof item.output === "string" ? item.output : "",
        };
      }
      if (
        item.namespace === "functions" &&
        item.name === "figure_help" &&
        item.id.startsWith("code-mode-figure-help:")
      ) {
        return {
          ...base,
          kind: "tool",
          running: live || undefined,
          values: [{ kind: "op", verb: "Checked", label: "visualization capabilities" }],
        };
      }
      if (
        item.namespace === "functions" &&
        item.name === "image" &&
        item.id.startsWith("code-mode-image:") &&
        typeof item.output === "string" &&
        /^[0-9a-f]{64}$/.test(item.output)
      ) {
        return {
          ...base,
          kind: "tool",
          running: live || undefined,
          images: [item.output],
          values: [{ kind: "read", verb: "View", label: "Image" }],
        };
      }
      if (
        item.namespace === "functions" &&
        (item.name === "schedule_wakeup" || item.name === "scheduled_wakeup") &&
        item.id.startsWith(`wakeup:${item.name}:`) &&
        typeof item.output === "string"
      ) {
        let receipt;
        try {
          receipt = JSON.parse(item.output);
        } catch {
          return;
        }
        const at = Date.parse(receipt?.at);
        if (!Number.isFinite(at)) return;
        const scheduled = item.name === "schedule_wakeup";
        const reason = typeof receipt.reason === "string" ? receipt.reason.trim() : "";
        return {
          ...base,
          content: undefined,
          kind: "tool",
          values: [
            {
              kind: "op",
              verb: scheduled ? "Schedule" : "Resume",
              label: `${scheduled ? "Wake-up scheduled for" : "Woke up at"} ${wakeTime(at)}${reason ? " · " + reason : ""}`,
            },
          ],
        };
      }
      // Other function outputs are model context, except the canonical exec diagnostic.
      if (
        item.namespace !== "functions" ||
        item.name !== "exec" ||
        !item.id.startsWith("code-mode-error:")
      )
        return;
      const diagnostic = typeof item.output === "string" ? item.output.trimEnd() : "";
      return {
        ...base,
        kind: "error",
        outcome: "error",
        values: [
          {
            kind: "error",
            verb: "Error",
            label: "exec script failed",
            failed: true,
            tail: diagnostic ? diagnostic.split("\n") : undefined,
          },
        ],
      };
    }
    case "reasoning": {
      const sections = (item.summary ?? []).map((part) => part.trim()).filter(Boolean);
      const values: Value[] = sections.map((body, index) => {
        return {
          kind: "reasoning",
          label: reasoningTitle(body),
          body,
          live: live && index === sections.length - 1,
        };
      });
      return {
        ...base,
        content: undefined,
        kind: "reasoning",
        running: live || undefined,
        values,
      };
    }
    case "commandExecution": {
      if (item.display?.omitFromTranscript) return undefined;
      // A retained turn can contain hundreds of commands outside the visible page.
      let values: Value[] | undefined;
      const running = item.status === "inProgress";
      const failed = item.status === "failed" || item.status === "declined";
      return {
        ...base,
        kind: "tool",
        running,
        outcome: failed ? "error" : undefined,
        get values() {
          return (values ??= commandValues(item));
        },
      };
    }
    case "fileChange": {
      const running = item.status === "inProgress";
      const failed = item.status === "failed" || item.status === "declined";
      const values: Value[] = item.changes.length
        ? item.changes.map((c) => {
            const verb =
              c.kind.type === "add"
                ? "Create"
                : c.kind.type === "delete"
                  ? "Delete"
                  : c.kind.type === "update" && c.kind.move_path
                    ? "Move"
                    : "Edit";
            const path =
              c.kind.type === "update" && c.kind.move_path
                ? `${c.path} => ${c.kind.move_path}`
                : c.path;
            const { added, removed } = countDiffLines(c.diff, c.kind.type);
            const label = added || removed ? `+${added} −${removed}` : undefined;
            return {
              kind: "op",
              verb,
              path,
              label,
              code: c.diff || undefined,
              lang: c.diff ? "diff" : undefined,
              foldSource: c.diff ? true : undefined,
              running,
              failed,
            };
          })
        : // A completed code-mode edit carries its files only in a change receipt.
          retainedFileChange(item)
          ? []
          : [{ kind: "op", verb: "Edit", running, failed }];
      return {
        ...base,
        kind: "tool",
        running,
        outcome: failed ? "error" : undefined,
        retainedFileChange: retainedFileChange(item) || undefined,
        values,
      };
    }
    case "mcpToolCall": {
      const running = item.status === "inProgress";
      const failed = item.status === "failed";
      const tail = extractMcpTail(item.result, item.error);
      const value: Value = {
        kind: "op",
        verb: "Call",
        label: `${item.server}:${item.tool}`,
        code: mcpToolEnvelope(item),
        lang: "json",
        opaqueJSON: true,
        foldOutput: "auto",
        running,
        failed,
        duration: item.durationMs ?? undefined,
        tail,
      };
      return {
        ...base,
        kind: "tool",
        running,
        outcome: failed ? "error" : undefined,
        values: [value],
      };
    }
    case "dynamicToolCall": {
      const running = item.status === "inProgress";
      const failed = item.status === "failed" || item.success === false;
      const argsCode = formatJsonCode(item.arguments);
      const parts: string[] = [];
      const images: string[] = [];
      const audio: string[] = [];
      for (const content of item.contentItems ?? []) {
        if (content.type === "inputText") parts.push(content.text);
        else if (content.type === "inputImage") images.push(content.imageUrl);
        else if (inlineAudio.test(content.audioUrl)) audio.push(content.audioUrl);
        else parts.push("[Audio unavailable]");
      }
      const label = item.namespace ? `${item.namespace}:${item.tool}` : item.tool;
      const value: Value = {
        kind: "op",
        verb: "Call",
        label,
        code: argsCode,
        lang: argsCode ? "json" : undefined,
        running,
        failed,
        duration: item.durationMs ?? undefined,
        tail: linesOf(parts.join("\n")),
      };
      return {
        ...base,
        kind: "tool",
        running,
        outcome: failed ? "error" : undefined,
        values: [value],
        images: images.length ? images : undefined,
        audio: audio.length ? audio : undefined,
      };
    }
    case "webSearch":
      return {
        ...base,
        kind: "tool",
        running: live || undefined,
        values: [{ kind: "search", verb: "search", label: item.query }],
      };
    case "imageView":
      return {
        ...base,
        kind: "tool",
        running: live || undefined,
        images: [item.path],
        values: [{ kind: "read", verb: "View", path: item.path }],
      };
    case "titleChange":
    case "projectSwitch": {
      const from = item.from ?? "None";
      const verb = item.type === "titleChange" ? "Title" : "Project";
      const label =
        from && item.to
          ? `\`${from}\` → \`${item.to}\``
          : item.to
            ? `\`${item.to}\``
            : from
              ? `\`${from}\``
              : undefined;
      return {
        ...base,
        kind: "tool",
        running: live || undefined,
        values: [{ kind: "op", verb, label }],
      };
    }
    case "imageGeneration": {
      const source = item.savedPath || ("result" in item && item.result ? item.id : undefined);
      const running = item.status === "in_progress" || item.status === "generating";
      const failed = item.status === "failed" || !!item.failure;
      return {
        ...base,
        kind: "tool",
        running,
        outcome: failed ? "error" : undefined,
        images: source ? [source] : undefined,
        values: [
          {
            kind: "read",
            verb: source ? "Generated" : "Generate",
            label: "image",
            path: item.savedPath,
            running,
            failed,
          },
        ],
      };
    }
    case "subAgentActivity": {
      const target = item.agentPath;
      const owner = threadId ?? agent;
      const traffic = {
        started: { kind: "start", from: owner, to: target, detail: "Started" },
        interacted: { kind: "message", from: owner, to: target, detail: "Contacted" },
        completed: {
          kind: "final",
          from: target,
          to: owner,
          detail: "Completed · reply pending",
        },
        interrupted: { kind: "interrupted", from: owner, to: target, detail: "Interrupted" },
      }[item.kind];
      const assignment = item.assignment ?? undefined;
      return {
        ...base,
        kind: traffic.kind === "start" ? "start" : "agent",
        assignment: !!assignment,
        assignmentTo: assignment ? target : undefined,
        assignmentText: assignment,
        identities: [
          {
            name: target,
            label: target.split("/").at(-1) || target,
            aliases: [target, item.agentThreadId],
          },
        ],
        traffic,
      };
    }
    case "agentMail": {
      const emptyReply = item.kind === "reply" && !item.text.trim();
      const traffic = {
        message: { kind: "message", detail: "Message received" },
        assignment: { kind: "message", detail: "Assignment received" },
        reply: {
          kind: "final",
          detail: emptyReply ? "Reply delivered · no response" : "Reply delivered",
        },
        failed: { kind: "error", detail: "Failed" },
        interrupted: { kind: "interrupted", detail: "Interrupted" },
      }[item.kind];
      return {
        ...base,
        kind: item.kind === "reply" ? "reply" : "agent",
        outcome: item.kind === "failed" ? "error" : undefined,
        traffic: {
          ...traffic,
          from: item.sender,
          to: item.recipient,
          incoming: true,
        },
        values: [
          {
            kind: "message",
            body: emptyReply ? "" : item.text,
            summary: item.summary ?? undefined,
            details: item.details ?? undefined,
          },
        ],
        sourceReceipts: item.sourceReceipts?.map(({ reference, diagnostic }) =>
          sourceValue(reference, diagnostic),
        ),
      };
    }
    case "collabAgentToolCall": {
      const from = item.senderThreadId;
      const names = item.observation?.agentNames;
      const recipients = item.receiverThreadIds.map((id, index) => names?.[index] || id);
      const [to, ...otherRecipients] = recipients;
      const status = item.status;
      if (item.tool === "listAgents" || item.tool === "inspectAgent") {
        const count = names?.length;
        const label =
          item.tool === "inspectAgent"
            ? `Inspected ${to ?? "agent"}`
            : count === undefined
              ? "Listed agents"
              : `Listed ${count} ${count === 1 ? "agent" : "agents"}`;
        return { ...base, kind: "progress", values: [{ kind: "progress", from, body: label }] };
      }
      if (item.tool === "wait") {
        const wait = item.observation?.wait;
        const phase = status === "inProgress" ? "Waiting for" : "Waited for";
        const label = recipients.length
          ? wait
            ? `${phase} ${wait.mode} of`
            : phase
          : `${phase} agent activity`;
        const wake = wait?.wakeReason;
        const reason = wake
          ? {
              agentsReady: "agent results ready",
              message: "message received",
              progress: "progress available",
            }[wake]
          : undefined;
        return {
          ...base,
          kind: "agent",
          values: [
            {
              kind: "progress",
              from,
              label,
              live: status === "inProgress",
              waitReason: status === "interrupted" || status === "failed" ? status : reason,
              waits: item.receiverThreadIds.map((id, index) => {
                const state = item.agentsStates[id]?.status;
                const ready = wait?.readyThreadIds.includes(id);
                return {
                  name: recipients[index] ?? id,
                  status:
                    ready && (!state || state === "running" || state === "pendingInit")
                      ? "result ready"
                      : state,
                };
              }),
            },
            ...Object.entries(item.agentsStates).flatMap(([name, state]) =>
              state?.message
                ? [{ kind: "message", from: name, to: from, body: state.message }]
                : [],
            ),
          ],
        };
      }
      const failed = status === "failed";
      const kind = failed
        ? "error"
        : status === "interrupted" || item.tool === "interruptAgent"
          ? "interrupted"
          : item.tool === "spawnAgent" || item.tool === "resumeAgent"
            ? "start"
            : "message";
      const detail = {
        spawnAgent: "Start",
        resumeAgent: "Resume",
        sendInput: "Send input",
        sendMessage: "Message",
        followupTask: "Follow up",
        closeAgent: "Close",
        interruptAgent: "Interrupt",
      }[item.tool];
      const body = item.prompt ?? undefined;
      return {
        ...base,
        kind: kind === "start" ? "start" : "agent",
        outcome: failed ? "error" : undefined,
        text: body,
        traffic: { kind, from, to, otherRecipients, detail },
      };
    }
    case "contextResetOutcome":
      return {
        ...base,
        kind: "compaction",
        text: `Context reset ${item.status}`,
        outcome: item.status === "failed" ? "error" : undefined,
        values: [
          {
            kind: "compaction",
            label: `Context reset ${item.status}`,
            body: item.diagnostic ?? undefined,
            detailsAvailable: item.diagnostic ? {} : undefined,
          },
        ],
      };
    case "contextCompaction": {
      const reset = item.summaryFree || item.sourceAcquisition?.purpose === "reload";
      let label = reset ? "Resetting context" : "Compacting context";
      if (!live) {
        label = reset
          ? contextResetLabel(item.contextTokens, item.contextWindow)
          : "Context compacted";
        const { startedAtMs, completedAtMs } = item;
        if (reset && startedAtMs != null && completedAtMs != null && completedAtMs >= startedAtMs) {
          label += ` • ${duration(completedAtMs - startedAtMs)}`;
        }
      }
      return {
        ...base,
        kind: "compaction",
        text: label,
        values: [
          {
            kind: "compaction",
            label,
            body: item.summary ?? undefined,
            detailsAvailable: live ? undefined : {},
          },
        ],
        sourceReceipts: live
          ? undefined
          : item.sourceAcquisition?.sources.map(({ reference, diagnostic, success }) =>
              sourceValue(reference, diagnostic, success),
            ),
      };
    }
    case "enteredReviewMode":
    case "exitedReviewMode":
      return {
        ...base,
        kind: "system",
        text:
          item.review ||
          (item.type === "enteredReviewMode" ? "Entered review mode" : "Exited review mode"),
      };
    case "hookRun":
      return {
        ...hookRunToEntry(item.run, seq, turnId, agent),
        itemId: item.id,
      };
    case "hookPrompt": {
      const firstId = item.fragments[0]?.hookRunId ?? "";
      const [eventKebab = "", ...rest] = firstId.split(":");
      const eventName = eventKebab === "subagent-stop" ? "subagentStop" : "stop";
      const sourcePath = rest.length >= 2 ? rest.slice(1).join(":") : "";
      const run: HookRunSummary = {
        id: firstId || item.id,
        eventName,
        handlerType: "command",
        executionMode: "sync",
        scope: "turn",
        sourcePath,
        source: "user",
        displayOrder: 0n,
        status: "blocked",
        statusMessage: null,
        command: null,
        startedAt: 0n,
        completedAt: null,
        durationMs: null,
        entries: item.fragments
          .map((f) => f.text.trim())
          .filter(Boolean)
          .map((text) => ({ kind: "feedback" as const, text })),
      };
      return {
        ...hookRunToEntry(run, seq, turnId, agent),
        itemId: item.id,
      };
    }
    default:
      return {
        ...base,
        kind: "system",
        text: item.type,
      };
  }
}

interface HookRecord {
  key: string;
  id: string;
  turnId: string | null;
  afterItemId?: string;
  afterNonHookId?: string;
  afterItemCount: number;
  run: HookRunSummary;
}

export function hookRunToEntry(
  run: HookRunSummary,
  seq: number,
  turnId?: string,
  agent = "/root",
): Entry {
  const running = run.status === "running";
  const failed = isHookFailed(run);
  const sourceName = run.sourcePath ? run.sourcePath.split("/").at(-1) : undefined;
  const command = run.command?.trim() || undefined;
  const target = command ?? sourceName;
  const labelParts = [
    run.eventName,
    target ? `\`${target}\`` : undefined,
    run.statusMessage || undefined,
  ].filter(Boolean);
  const tail = run.entries
    .flatMap((entry) => entry.text.split("\n"))
    .filter((line) => line.length > 0);
  if (failed && !tail.length && run.statusMessage) tail.push(run.statusMessage);
  const rawStarted = Number(run.startedAt);
  const observed =
    Number.isFinite(rawStarted) && rawStarted > 0
      ? rawStarted < 1e12
        ? rawStarted * 1000
        : rawStarted
      : undefined;
  return {
    seq,
    position: seq,
    itemId: `hook:${run.id}`,
    turnId,
    agent,
    observed,
    kind: "hook",
    running: running || undefined,
    outcome: failed ? "error" : undefined,
    values: [
      {
        kind: "hook",
        label: labelParts.join(" · "),
        duration: run.durationMs != null ? Number(run.durationMs) : undefined,
        running,
        failed,
        tail: tail.length ? tail : undefined,
        hook: {
          event: run.eventName,
          name: target,
          message: run.statusMessage ?? undefined,
          status: run.status,
          hasError: failed,
          blocked: run.status === "blocked",
        },
      },
    ],
  };
}

function legacyQuestionId(
  reply: LegacyQuestionReply,
  calls: ReadonlyMap<string, QuestionCall>,
  partialHistory: boolean,
) {
  const byItem = calls.get(reply.itemId);
  if (byItem) return byItem.questions[reply.index]?.id;
  // An unseen page can contain the original question or another text match.
  if (partialHistory || !reply.question) return;
  // Old terminals put at most 512 UTF-8 bytes of the original prompt on
  // the wire, removing invalid bytes at the boundary and flattening newlines.
  const bytes = new Uint8Array(512);
  let id: string | undefined;
  for (const call of calls.values()) {
    const candidate = call.questions[reply.index];
    if (!candidate) continue;
    const { written } = encoder.encodeInto(candidate.question, bytes);
    const question = decoder.decode(bytes.subarray(0, written)).replace(/[\r\n]/g, " ");
    if (candidate.question !== reply.question && question !== reply.question) continue;
    if (id !== undefined) return;
    id = candidate.id;
  }
  return id;
}

function hookDedupKey(run: HookRunSummary): string {
  return `${run.id}:${run.startedAt}:${run.completedAt ?? ""}`;
}

type CachedFeedEntry = {
  replyStatus?: Turn["status"] | "historical";
  entry: ProjectedEntry;
  seq: number;
  turnIndex: number;
  turnId: string;
  live: boolean;
  attachment: string | undefined;
};

export function buildFeed(
  turns: Turn[],
  attachment?: string,
  liveItemIds?: ReadonlySet<string>,
  hooks: readonly HookRecord[] = [],
  {
    indexItem,
    commandRows,
    itemRows,
    modelProvider,
    partialHistory = false,
  }: {
    commandRows?: WeakMap<ThreadItem, Entry>;
    itemRows?: WeakMap<ThreadItem, CachedFeedEntry>;
    indexItem?: (turn: Turn, itemIndex: number, entry: Entry) => void;
    modelProvider?: string;
    partialHistory?: boolean;
  } = {},
): Feed {
  const entries: Record<number, Entry> = {};
  const replyProvider = modelProvider === GEMINI_WEB ? "gemini" : "mekugi";
  let latestFollowUp: Entry | undefined;
  const order: number[] = [];
  const unsettled = new Map<
    string,
    {
      question: Question;
      summary: QuestionSummary;
      value: Value;
      entrySeq: number;
      turnId: string;
      itemId: string;
    }
  >();
  const calls = new Map<string, QuestionCall>();
  let seq = 0;
  const delivered = new Set<string>();
  const turnHookCounts = new Map<string, Map<string, number>>();
  for (const turn of turns) {
    for (const item of turn.items) {
      if (item.type === "agentMail" && item.completionActivityId)
        delivered.add(item.completionActivityId);
      if (item.type === "hookRun") {
        let counts = turnHookCounts.get(turn.id);
        if (!counts) {
          counts = new Map();
          turnHookCounts.set(turn.id, counts);
        }
        const key = hookDedupKey(item.run);
        counts.set(key, (counts.get(key) ?? 0) + 1);
      }
    }
  }
  const emittedHooks = new Set<string>();
  const emitHook = (record: HookRecord) => {
    if (emittedHooks.has(record.key)) return;
    if (record.turnId && record.run.status !== "running") {
      const counts = turnHookCounts.get(record.turnId);
      const key = hookDedupKey(record.run);
      const remaining = counts?.get(key) ?? 0;
      if (remaining > 0) {
        counts!.set(key, remaining - 1);
        emittedHooks.add(record.key);
        return;
      }
    }
    emittedHooks.add(record.key);
    seq++;
    entries[seq] = {
      ...hookRunToEntry(record.run, seq, record.turnId ?? undefined),
      rowKey: `hook:${record.key}`,
    };
    order.push(seq);
  };
  const hooksByTurn = new Map<string, HookRecord[]>();
  for (const hook of hooks) {
    if (!hook.turnId) continue;
    const list = hooksByTurn.get(hook.turnId);
    if (list) list.push(hook);
    else hooksByTurn.set(hook.turnId, [hook]);
  }
  for (let t = 0; t < turns.length; t++) {
    const turn = turns[t];
    const turnHooks = hooksByTurn.get(turn.id) ?? [];
    // Active snapshots can include hook rows that retained history omits.
    // Resolve shifted anchors once for both follow-up scanning and rendering.
    let positions: Map<string, number> | undefined;
    for (const [index, hook] of turnHooks.entries()) {
      const { afterItemId, afterItemCount } = hook;
      if (!afterItemId || turn.items[afterItemCount - 1]?.id === afterItemId) continue;
      positions ??= new Map(turn.items.map((item, i) => [item.id, i + 1]));
      const position =
        positions.get(afterItemId) ??
        (hook.afterNonHookId !== undefined ? positions.get(hook.afterNonHookId) : 0);
      if (position !== undefined) turnHooks[index] = { ...hook, afterItemCount: position };
    }
    if (turnHooks.length > 1) turnHooks.sort((a, b) => a.afterItemCount - b.afterItemCount);
    let lastMessage = turn.items.length - 1;
    while (lastMessage >= 0) {
      const { type } = turn.items[lastMessage];
      if (type === "agentMessage" || type === "userMessage") break;
      lastMessage--;
    }
    let offerIndex = -1;
    const offersFollowUps = turn.status === "completed" || turn.status === "interrupted";
    if (offersFollowUps) {
      let scanHookIdx = 0;
      let afterHookBlock = false;
      for (let i = 0; i < turn.items.length; i++) {
        while (scanHookIdx < turnHooks.length && turnHooks[scanHookIdx].afterItemCount <= i) {
          if (turnHooks[scanHookIdx++].run.status === "blocked") afterHookBlock = true;
        }
        const item = turn.items[i];
        if (item.type === "userMessage") {
          offerIndex = -1;
          afterHookBlock = false;
        } else if (
          item.type === "hookPrompt" ||
          (item.type === "hookRun" && item.run.status === "blocked")
        ) {
          afterHookBlock = true;
        } else if (
          item.type === "agentMessage" &&
          !item.delivery &&
          (!item.phase || item.phase === "final_answer") &&
          !liveItemIds?.has(item.id)
        ) {
          if (replyContent(item.text, replyProvider).followUps) {
            offerIndex = i;
            afterHookBlock = false;
          } else if (!afterHookBlock) {
            offerIndex = -1;
          }
        }
      }
    }
    let hookIdx = 0;
    for (let i = 0; i < turn.items.length; i++) {
      while (hookIdx < turnHooks.length && turnHooks[hookIdx].afterItemCount <= i) {
        emitHook(turnHooks[hookIdx++]);
      }
      const item = turn.items[i];
      if (item.type === "subAgentActivity" && delivered.has(item.id)) continue;
      const nextSeq = seq + 1;
      const live = !!liveItemIds?.has(item.id);
      const replyStatus =
        item.type === "agentMessage" &&
        !item.delivery &&
        (!item.phase || item.phase === "final_answer") &&
        !live
          ? offersFollowUps
            ? i === offerIndex
              ? "completed"
              : "historical"
            : i === lastMessage
              ? turn.status
              : "historical"
          : undefined;
      const cached = itemRows?.get(item);
      let entry: ProjectedEntry | undefined =
        cached &&
        cached.seq === nextSeq &&
        cached.turnIndex === t + 1 &&
        cached.turnId === turn.id &&
        cached.live === live &&
        cached.replyStatus === replyStatus &&
        cached.attachment === attachment
          ? cached.entry
          : item.type === "commandExecution"
            ? commandRows?.get(item)
            : undefined;
      if (!entry || entry.seq !== nextSeq || entry.turnId !== turn.id) {
        entry = itemToEntry(
          item,
          nextSeq,
          t + 1,
          turn.id,
          "/root",
          live,
          attachment,
          modelProvider,
        );
        if (entry) {
          if (entry.text && replyStatus === "completed") {
            Object.assign(entry, replyContent(entry.text, replyProvider));
          } else if (entry.text && (replyStatus === "historical" || replyStatus === "failed")) {
            // An async answer can extend the same turn after a final reply, and a
            // failed reply must not expose raw follow-up XML. Keep prose only.
            entry.text = replyContent(entry.text, replyProvider).text;
          } else if (entry.text && replyStatus === "inProgress") {
            entry.text = streamingProse(entry.text, modelProvider === GEMINI_WEB);
          }
          if (item.type === "commandExecution") commandRows?.set(item, entry);
          if (
            itemRows &&
            !entry.questionReplies &&
            !(item.type === "agentMessage" && item.delivery === "async" && item.questions?.length)
          ) {
            itemRows.set(item, {
              replyStatus,
              entry,
              seq: nextSeq,
              turnIndex: t + 1,
              turnId: turn.id,
              live,
              attachment,
            });
          }
        }
      }
      if (!entry) continue;
      if (entry.questionReplies) {
        const unmatched: QuestionSummary[] = [];
        const matched: QuestionReplyAnchorItem[] = [];
        let anchorTarget: { seq: number; turnId: string; itemId: string } | undefined;
        let imageTarget: { summary: QuestionSummary; value: Value } | undefined;
        for (const reply of entry.questionReplies) {
          const id = "id" in reply ? reply.id : legacyQuestionId(reply, calls, partialHistory);
          if (!id) {
            if ("itemId" in reply)
              unmatched.push({ question: reply.question ?? "", answer: reply.other });
            continue;
          }
          const pending = unsettled.get(id);
          if (!pending) continue;
          const label = questionReplyAnchorLabel(
            pending.question.question,
            pending.question.header,
          );
          if ("choice" in reply) {
            const option = pending.question.options?.[reply.choice - 1];
            if (!option) continue;
            pending.summary.answer = option.label;
            pending.summary.note = reply.note;
            matched.push({
              label,
              answer: reply.note ? option.label + ": " + reply.note : option.label,
            });
          } else if ("other" in reply) {
            pending.summary.answer = reply.other;
            matched.push({ label, answer: reply.other });
          } else {
            pending.summary.skipped = true;
            matched.push({ label, skipped: true });
          }
          anchorTarget ??= {
            seq: pending.entrySeq,
            turnId: pending.turnId,
            itemId: pending.itemId,
          };
          imageTarget ??= pending;
          unsettled.delete(id);
        }
        if (imageTarget && entry.images?.length) {
          const images = entry.images.map((_, index) => ({ itemId: item.id, index }));
          if (entry.questionReplies.length === 1) {
            imageTarget.summary.images = images;
          } else {
            // A multi-answer input does not identify which answer owns each image.
            const { value } = imageTarget;
            value.questionImages = [...(value.questionImages ?? []), ...images];
          }
        }
        // Keep the full Q&A canonical at the original Asked row. When visible
        // items intervened before the reply arrived, emit a compact one-line
        // timeline anchor at the reply point instead of repeating the Q&A.
        if (!unmatched.length) {
          if (
            !anchorTarget ||
            !matched.length ||
            !order.some((s) => s > anchorTarget.seq && entries[s]?.kind !== "question_reply")
          )
            continue;
          entries[++seq] = {
            seq,
            position: entry.position,
            itemId: item.id,
            turnId: turn.id,
            agent: entry.agent,
            observed: entry.observed,
            kind: "question_reply",
            text: questionReplyAnchorText(matched),
            questionReply: {
              targetTurnId: anchorTarget.turnId,
              targetItemId: anchorTarget.itemId,
              targetSeq: anchorTarget.seq,
              items: matched,
            },
          };
          order.push(seq);
          continue;
        }
        entries[++seq] = {
          seq,
          position: entry.position,
          itemId: item.id,
          turnId: turn.id,
          agent: entry.agent,
          observed: entry.observed,
          kind: "question",
          values: [{ kind: "question", verb: "Answer", questions: unmatched }],
        };
        order.push(seq);
        continue;
      }
      if (
        attachment &&
        item.type === "agentMessage" &&
        item.delivery === "async" &&
        item.questions?.length
      ) {
        const value = entry.values![0];
        const summaries = value.questions!;
        const entrySeq = seq + 1;
        const questions = item.questions.map((q, index) => {
          const question: Question = {
            id: q.id,
            header: q.header ?? undefined,
            question: q.question,
            options: questionOptions(q.options),
          };
          unsettled.set(q.id, {
            question,
            summary: summaries[index],
            value,
            entrySeq,
            turnId: turn.id,
            itemId: item.id,
          });
          return question;
        });
        calls.set(item.id, {
          id: `async:${item.id}`,
          threadId: attachment,
          blocking: false,
          questions,
        });
      }
      if (entry.followUps && t === turns.length - 1) latestFollowUp = entry;
      entries[++seq] = entry;
      indexItem?.(turn, i, entry);
      order.push(seq);
    }
    while (hookIdx < turnHooks.length) emitHook(turnHooks[hookIdx++]);
  }
  // A cached hook from a paged-out turn must not trail the newest reply.
  for (const hook of hooks) {
    if (!hook.turnId) emitHook(hook);
  }
  const questions = [...calls.values()].flatMap((call) => {
    const remaining = call.questions.filter((q) => unsettled.has(q.id));
    return remaining.length ? [{ ...call, questions: remaining }] : [];
  });
  return { attachment, order, entries, questions, latestFollowUp, revision: seq };
}

// File-change events send raw contents for additions and deletions, unlike shell observations.
function nativePatchDiff(kind: "add" | "delete" | "update", diff: string): string {
  if (kind === "update" || !diff) return diff;
  const header = kind === "add" ? "@@ -0 +1 @@" : "@@ -1 +0 @@";
  const sign = kind === "add" ? "+" : "-";
  const lines = diff
    .replace(/\n$/, "")
    .split("\n")
    .map((line) => sign + line);
  return [header, ...lines].join("\n");
}

function previewFile({ path, kind, diff }: FileUpdateChange): ReviewFile {
  const movedTo = kind.type === "update" ? kind.move_path : undefined;
  return {
    Path: path,
    BeforePath: kind.type === "add" ? undefined : path,
    AfterPath: kind.type === "delete" ? undefined : (movedTo ?? path),
    Action: kind.type === "add" ? "A" : kind.type === "delete" ? "D" : movedTo ? "R" : "M",
    Diff: diff,
  };
}

function previewId(thread: string, turn: string, item: string): string {
  return `${thread}\0${turn}\0${item}`;
}

// Per-key reactive cell store without SvelteMap's shared version signal.
// Reading a missing key subscribes only to that key's cell so updates to
// another key (such as streaming deltas) never wake unrelated transcript rows.
class KeyedBox<V> {
  value = $state.raw<V | undefined>(undefined);
}

class KeyedState<K, V> {
  #boxes = new Map<K, KeyedBox<V>>();
  #present = new Set<K>();

  // Pre-allocate the reactive cell outside any active reaction so Svelte
  // subscribes effects and deriveds that later read an initially empty key.
  ensure(key: K): void {
    if (!this.#boxes.has(key)) this.#boxes.set(key, new KeyedBox<V>());
  }

  get(key: K): V | undefined {
    return this.#boxes.get(key)?.value;
  }

  peek(key: K): V | undefined {
    const box = this.#boxes.get(key);
    return box ? untrack(() => box.value) : undefined;
  }

  has(key: K): boolean {
    return this.#present.has(key);
  }

  set(key: K, value: V): void {
    let box = this.#boxes.get(key);
    if (!box) {
      box = new KeyedBox<V>();
      this.#boxes.set(key, box);
    }
    this.#present.add(key);
    box.value = value;
  }

  delete(key: K): boolean {
    if (!this.#present.delete(key)) return false;
    const box = this.#boxes.get(key);
    if (box) box.value = undefined;
    return true;
  }

  clear(): void {
    if (!this.#present.size) return;
    for (const key of this.#present) {
      const box = this.#boxes.get(key);
      if (box) box.value = undefined;
    }
    this.#present.clear();
  }

  reset(): void {
    this.clear();
    this.#boxes.clear();
  }
}

const changesPageSize = 20;
const receiptPageSize = 100;
const allChangeScopes = { includeExternal: true, includeEphemeral: true };

function retainedFileChange(item: ThreadItem | undefined): boolean {
  return item?.type === "fileChange" && item.status === "completed" && !item.changes.length;
}

type ReceiptTarget = { turnId: string; item: ThreadItem };

function changeFileReview(file: ThreadChangeFileDiff): ReviewFile {
  const path = file.absolutePath ?? file.path;
  return {
    Path: path,
    BeforePath: file.status === "A" ? undefined : (file.movedFrom ?? path),
    AfterPath: file.status === "D" ? undefined : path,
    Action: file.status,
    Diff: file.unifiedDiff,
    Binary: file.isBinary,
    Incomplete: file.coverageNotes?.join("; "),
    Added: file.additions,
    Removed: file.deletions,
  };
}

function changesToReview(
  response: ThreadChangesReadResponse,
  caller: string,
  callerName: (id: string) => string,
): SavedReview {
  const origins = new Map(
    response.changes.map((change) => [
      change.changeId,
      {
        Change: change.changeId,
        Caller: change.authorThreadId ? callerName(change.authorThreadId) : "",
        Source: change.sourceLabel,
      },
    ]),
  );
  const files: ReviewedFile[] = response.files.map((file) => {
    const fileOrigins = (file.changeIds ?? [])
      .map((id) => origins.get(id))
      .filter((origin) => origin !== undefined);
    const path = file.absolutePath ?? file.path;
    const key = caller ? JSON.stringify([path, file.changeIds]) : path;
    return {
      key,
      path,
      status: file.status,
      generated: file.generated || undefined,
      diff: changeFileReview(file),
      origins: fileOrigins,
      counts: { Added: file.additions, Removed: file.deletions },
    };
  });
  const net = { Added: response.totalAdditions, Removed: response.totalDeletions };
  const callers = (response.callers ?? []).map((entry) => ({
    caller: entry.threadId,
    count: entry.fileCount,
    counts: { Added: entry.additions, Removed: entry.deletions },
  }));
  const filePaths = response.filePaths?.length
    ? [...response.filePaths]
    : files.map((file) => file.path);
  return {
    caller,
    turns: response.turns,
    fileCount: response.fileCount ?? files.length,
    filePaths,
    workspace: response.workspace ?? "",
    coverage: response.incomplete ? "Partial capture" : "",
    callers,
    counts: {
      Callers: Object.fromEntries(callers.map((entry) => [entry.caller, entry.counts])),
      Net: files.length ? net : null,
    },
    files,
  };
}

function usageFields(usage: ThreadTokenUsage) {
  const measured = !usage.usageUnavailable;
  return {
    inputTokens: measured ? usage.total.inputTokens : undefined,
    cachedInputTokens: measured ? usage.total.cachedInputTokens : undefined,
    outputTokens: measured ? usage.total.outputTokens : undefined,
    reasoningOutputTokens: measured ? usage.total.reasoningOutputTokens : undefined,
    usagePartial: usage.usagePartial,
    cost: usage.estimatedCostUsd,
    costPartial: usage.costPartial,
    tps: usage.outputTokensPerSecond,
    work: usage.workDurationMs,
    workSince: usage.workStartedAt == null ? undefined : usage.workStartedAt * 1000,
    lastResponse: usage.lastResponseAt == null ? undefined : usage.lastResponseAt * 1000,
    lastCompleted: usage.lastCompletedAt == null ? undefined : usage.lastCompletedAt * 1000,
    turns: usage.turns ?? undefined,
    roundtrips: usage.roundtrips ?? undefined,
    roundtripsPartial: usage.roundtripsPartial,
    context: usage.last.totalTokens || (usage.modelContextWindow ? 0 : undefined),
    window: usage.modelContextWindow ?? undefined,
    contextEstimated: Boolean(usage.contextEstimated),
  };
}

function threadAgentPath(thread: Thread): string | undefined {
  const source = thread.source;
  if (typeof source !== "object" || !source || !("subAgent" in source)) return undefined;
  const sub = source.subAgent;
  if (typeof sub !== "object" || !sub || !("thread_spawn" in sub)) return undefined;
  return sub.thread_spawn.agent_path ?? undefined;
}

function threadToAgent(thread: Thread, depth: number): Agent {
  const canonicalPath = depth === 0 ? "/root" : threadAgentPath(thread);
  const name = canonicalPath || thread.agentNickname || thread.id;
  const label =
    depth === 0
      ? "main"
      : canonicalPath
        ? canonicalPath.replace(/^\/root\//, "")
        : thread.agentNickname || thread.name || thread.id;
  const usage = thread.tokenUsage ? usageFields(thread.tokenUsage) : undefined;
  return {
    name,
    label,
    aliases: [
      name,
      thread.id,
      ...(thread.agentNickname && thread.agentNickname !== name ? [thread.agentNickname] : []),
    ],
    thread: thread.id,
    role: thread.agentRole ?? undefined,
    depth,
    state: threadStatusToAgentState(thread.status),
    skills: thread.extra?.skills?.length ? thread.extra.skills : undefined,
    activity: thread.extra?.activity,
    ...usage,
    context: thread.contextTokens ?? usage?.context,
    window: thread.contextWindow ?? usage?.window,
  };
}

const maxCachedHookThreads = 20;
const maxRoutineHooksPerThread = 200;
const maxFailedHooksPerThread = 200;
type HookCache = Map<string, { records: HookRecord[]; sequence: number }>;
type ProcessChange = Extract<ServerNotification, { method: "thread/backgroundTerminals/changed" }>;

function threadMayHaveProcesses(thread: Thread): boolean {
  if (thread.status.type === "notLoaded") return false;
  const count = thread.extra?.backgroundTerminalCount;
  return typeof count === "number" ? count > 0 : true;
}
const processChangeReads = new WeakMap<ProcessChange, Promise<BackgroundTerminalsPage>>();

function isHookFailed(run: HookRunSummary): boolean {
  return run.status === "failed" || run.status === "blocked" || run.status === "stopped";
}

function trimHooks(hooks: HookRecord[]): HookRecord[] {
  let routine = 0;
  let failed = 0;
  for (const h of hooks) {
    if (isHookFailed(h.run)) failed++;
    else if (h.run.status !== "running") routine++;
  }
  if (routine <= maxRoutineHooksPerThread && failed <= maxFailedHooksPerThread) return hooks;
  let dropRoutine = Math.max(0, routine - maxRoutineHooksPerThread);
  let dropFailed = Math.max(0, failed - maxFailedHooksPerThread);
  return hooks.filter((h) => {
    if (h.run.status === "running") return true;
    if (isHookFailed(h.run)) {
      if (dropFailed > 0) {
        dropFailed--;
        return false;
      }
      return true;
    }
    if (dropRoutine > 0) {
      dropRoutine--;
      return false;
    }
    return true;
  });
}

type SavedFileListener = {
  needsCheck(): boolean;
  saved(path: string, sequence?: number): void;
};

export class Stream {
  session = $state.raw<Session | undefined>();
  input = $state.raw<Input | undefined>();
  status = $state.raw<Status>({});
  // Structural snapshot. Use entry(seq) for live content.
  main = $state.raw<Feed>(empty);
  roster = $state.raw<Roster>({ total: 0, agents: [] });
  family = $state.raw<{ root: string; threads: string[] } | undefined>();
  rosterLines = $state.raw<SavedReview["counts"]["Callers"]>({});
  // Preserve sparse pushes, including clears, across an in-flight subtree read.
  #familyActions = new Map<string, string | null>();
  #readingFamily?: string;
  #subtreeRead?: Set<string>;
  #rosterCountRead = false;
  #rosterCountsRoot?: string;
  #rosterCountsDirty = false;
  review = $state.raw<SavedReview | null>(null);
  reviewCaller = $state("");
  reviewCursor = $state<string>();
  reviewError = $state<string>();
  reviewLoading = $state(false);
  reviewOverview = $state.raw<{
    fileCount: number;
    filePaths: string[];
    callers: SavedReview["callers"];
    counts: SavedReview["counts"];
  }>({
    fileCount: 0,
    filePaths: [],
    callers: [],
    counts: { Callers: {}, Net: null },
  });
  live = $state.raw<Preview[]>([]);
  processes = $state.raw<BackgroundTerminal[]>([]);
  // Sampled by the composer clock. Avoid invalidating the UI on every token.
  lastActivityAt?: number;
  turnStartedAt = $state<number>();
  activeTurnId = $state<string | undefined>();
  latestCompletedTurnId = $state<string | undefined>();

  #echoes = $state.raw<Entry[]>([]);
  #nextEcho = -1;
  latestDelivery = $state.raw<
    | {
        clientId: string;
        itemId?: string;
        turnId?: string;
        state: DeliveryState;
        error?: string;
        terminal?: boolean;
      }
    | undefined
  >();

  // RPC acceptance and publication are separate. Only the matching native
  // userMessage can replace this row, including when two prompts are identical.
  echoMessage(machine: Machine, thread: string, clientId: string, content: UserInput[]) {
    const remove = () => {
      this.#echoes = this.#echoes.filter((entry) => entry.itemId !== clientId);
      if (this.latestDelivery?.clientId === clientId && !this.latestDelivery.itemId)
        this.latestDelivery = undefined;
    };
    if (this.#machine === machine && this.#id === thread) {
      const entry = itemToEntry(
        { type: "userMessage", id: clientId, clientId, content, spilledPath: null },
        this.#nextEcho--,
        this.#turns.length + Number(!this.activeTurnId) || 1,
        this.activeTurnId ?? clientId,
      );
      if (entry?.kind === "user") {
        this.#echoes = [
          ...this.#echoes,
          {
            ...entry,
            rowKey: "pending:" + clientId,
            content: undefined,
            images: undefined,
          },
        ];
        this.latestDelivery = { clientId, state: "sending" };
      }
    }
    return remove;
  }

  markSent(machine: Machine, thread: string, clientId: string, turnId?: string): void {
    const current = this.latestDelivery;
    if (this.#machine !== machine || this.#id !== thread || current?.clientId !== clientId) return;
    const nextTurnId = current.turnId ?? turnId;
    const nextState = current.state === "sending" ? "sent" : current.state;
    if (nextTurnId !== current.turnId || nextState !== current.state) {
      this.latestDelivery = { ...current, turnId: nextTurnId, state: nextState };
    }
  }

  #advanceDeliveryRead(turnId: string): void {
    const current = this.latestDelivery;
    if (
      current?.itemId &&
      !current.terminal &&
      current.turnId === turnId &&
      (current.state === "sent" || current.state === "delivered" || current.state === "failed")
    ) {
      this.latestDelivery = { ...current, state: "read", error: undefined };
    }
  }

  #reconcileTerminalDelivery(turn: Pick<Turn, "id" | "status" | "error">): void {
    const current = this.latestDelivery;
    if (!current || current.turnId !== turn.id || turn.status === "inProgress") return;
    this.latestDelivery =
      turn.status === "failed"
        ? {
            ...current,
            state: "failed",
            error: turn.error?.message ?? current.error,
            terminal: true,
          }
        : undefined;
  }

  // Stable row seeds for grouping; each mounted row reads its current entry separately.
  transcriptEntries = $derived.by(() => {
    const { order, entries } = this.main;
    const rows = order.slice(this.#hiddenEntries).map((seq) => entries[seq]);
    return this.#echoes.length ? rows.concat(this.#echoes) : rows;
  });
  // Full loaded entry list (including rows currently above #hiddenEntries) so the
  // transcript scrubber includes the opening turn and earlier loaded messages.
  allTranscriptEntries = $derived.by(() => {
    const { order, entries } = this.main;
    const rows = order.map((seq) => entries[seq]);
    return this.#echoes.length ? rows.concat(this.#echoes) : rows;
  });
  get latestFollowUp(): Entry | undefined {
    const offer = this.main.latestFollowUp;
    const latest = this.#turns.at(-1);
    if (
      !this.#echoes.length &&
      offer &&
      latest &&
      offer.turnId === latest.id &&
      (latest.status === "completed" || latest.status === "interrupted")
    ) {
      return offer;
    }
  }
  hasEarlier = $derived.by(() => this.#hiddenEntries > 0 || !!this.#turnsBackwardsCursor);
  loadingEarlier = $state(false);
  hydrating = $state(false);
  scroll?: { top: number; pinned: boolean; anchor?: { id: string; offset: number } };
  byName = $derived(new Map(this.roster.agents.map((agent) => [agent.name, agent])));
  identities = $derived.by(() => {
    const identities = new Map<string, AgentIdentity>();
    const remember = (identity: AgentIdentity) => {
      for (const alias of identity.aliases) identities.set(alias, identity);
    };
    for (const agent of this.roster.agents) {
      for (const identity of agent.identities ?? []) remember(identity);
      remember({ name: agent.name, label: agent.label, aliases: agent.aliases ?? [agent.name] });
    }
    for (const seq of this.main.order) {
      for (const identity of this.main.entries[seq]?.identities ?? []) {
        const known = identity.aliases.map((alias) => identities.get(alias)).find(Boolean);
        for (const alias of identity.aliases) identities.set(alias, known ?? identity);
      }
    }
    return identities;
  });
  roles = $state.raw<string[]>([]);
  error = $state<string | undefined>();
  notice = $state<string | undefined>();
  retryNotice = $state<string>();
  gone = $state.raw<Gone | undefined>();
  jumps = $state(0);

  #id?: string;
  #machine = $state.raw<Machine>();
  #turns: Turn[] = [];
  #itemRows = new WeakMap<ThreadItem, CachedFeedEntry>();
  // Only streaming deltas differ from the stable grouping seeds in main.
  readonly #deltas = new KeyedState<number, Entry>();
  readonly #visibleRunningReasoning = new KeyedState<number, boolean>();
  #resolvedEntries = new Map<
    number,
    { base: Entry; effects?: Value[]; approval?: ActivityApproval; result: Entry }
  >();
  #deltaTargets = new Map<
    string,
    Map<string, { items: ThreadItem[]; index: number; seq: number }>
  >();
  #firstOwnTurn?: string;
  #turnsBackwardsCursor = $state<string>();
  #hiddenEntries = $state(0);
  #liveItemIds = new Set<string>();
  #hooks: HookRecord[] = [];
  #hooksByThread: HookCache;
  #hookSeq = 0;
  #reviewRevision = 0;
  #reviewSequence = 0;
  #savedFile?: SavedFileListener;
  #changesRefreshToken?: symbol;
  #changesRefreshDirty = false;
  #captures = new EditReceipts();
  readonly #editReceipts = new KeyedState<string, Value[]>();
  #workspaces = new Map<string, string>();
  #processReads = new Map<string, symbol>();
  #stopNotifications?: () => void;
  #stopApprovalRequests?: () => void;
  #pendingApprovalRequests = new Map<RequestId, string>();
  readonly #pendingApprovalCounts = new KeyedState<string, number>();
  readonly #liveApprovals = new KeyedState<string, ItemApproval>();
  #stopOpen?: () => void;
  #requests = new AbortController();
  #selected = false;
  #subscribed = $state(false);

  get attached(): boolean {
    return this.#subscribed;
  }
  #maySubscribe = false;
  #resumeError?: unknown;
  #hydration?: Promise<void>;
  #resumeRequest?: Promise<ThreadResumeResponse>;
  #predecessor?: Promise<void>;
  #catchupNotifications?: ServerNotification[];

  constructor(hooksByThread: HookCache = new Map()) {
    this.#hooksByThread = hooksByThread;
  }

  get connection(): Connection {
    return this.#machine?.connection ?? "connecting";
  }

  get machine(): Machine | undefined {
    return this.#machine;
  }

  get threadId(): string | undefined {
    return this.#id;
  }

  #addPendingApproval(requestId: RequestId, key: string): void {
    const previous = this.#pendingApprovalRequests.get(requestId);
    if (previous === key) return;
    if (previous) this.#deletePendingApproval(requestId);
    this.#pendingApprovalRequests.set(requestId, key);
    this.#pendingApprovalCounts.set(key, (this.#pendingApprovalCounts.peek(key) ?? 0) + 1);
  }

  #deletePendingApproval(requestId: RequestId): void {
    const key = this.#pendingApprovalRequests.get(requestId);
    if (!key) return;
    this.#pendingApprovalRequests.delete(requestId);
    const next = (this.#pendingApprovalCounts.peek(key) ?? 0) - 1;
    if (next > 0) this.#pendingApprovalCounts.set(key, next);
    else this.#pendingApprovalCounts.delete(key);
  }

  #clearPendingApprovals(): void {
    if (!this.#pendingApprovalRequests.size) return;
    this.#pendingApprovalRequests.clear();
    this.#pendingApprovalCounts.clear();
  }

  #resolveEntry(entry: Entry | undefined, cacheSeq?: number): Entry | undefined {
    if (!entry?.turnId || !entry.itemId || !this.#id) return entry;
    const { turnId, itemId } = entry;
    const target = this.#deltaTargets.get(turnId)?.get(itemId);
    const item = target?.items[target.index];
    const isCommand = item?.type === "commandExecution";
    const isFileChange = item?.type === "fileChange";
    const effects =
      !entry.running && (isCommand || entry.retainedFileChange)
        ? this.#editReceipts.get(previewId(this.#id, turnId, itemId))
        : undefined;
    const approval =
      item && (isCommand || isFileChange) ? this.approvalForItem(turnId, item) : undefined;
    if (!effects?.length && !approval) return entry;
    if (cacheSeq !== undefined) {
      const cached = this.#resolvedEntries.get(cacheSeq);
      if (
        cached &&
        cached.base === entry &&
        cached.effects === effects &&
        cached.approval === approval
      ) {
        return cached.result;
      }
    }
    let values = entry.values;
    if (entry.retainedFileChange && effects?.length) values = effects;
    if (values?.length && item && approval) {
      const last = values.length - 1;
      values = values.map((value, i) => {
        if (isCommand && i !== last) return value;
        if (approval === "pending") {
          return {
            ...value,
            verb: value.verb === "Running" ? "Run" : value.verb,
            running: false,
            approval,
          };
        }
        return { ...value, approval };
      });
    }
    if (!entry.retainedFileChange && effects?.length) values = [...(values ?? []), ...effects];
    const result = values === entry.values ? entry : { ...entry, values };
    if (cacheSeq !== undefined) {
      this.#resolvedEntries.set(cacheSeq, { base: entry, effects, approval, result });
    }
    return result;
  }

  entry(seq: number): Entry | undefined {
    const base = this.#deltas.get(seq) ?? this.main.entries[seq];
    return this.#resolveEntry(base, seq);
  }

  // Structural projection for transcript grouping: resolves receipts and
  // approvals without subscribing to streaming text/output deltas.
  structuralEntry(entry: Entry): Entry {
    return this.#resolveEntry(entry, entry.seq) ?? entry;
  }

  // Tracks only the one-time empty -> non-empty transition for running reasoning.
  hasReasoningContent(entry: Entry): boolean {
    if (entry.values?.length) return true;
    if (!entry.running) return false;
    return this.#visibleRunningReasoning.get(entry.seq) === true;
  }

  approvalForItem(turnId: string | undefined, item: ThreadItem): ActivityApproval | undefined {
    if (turnId && this.#id) {
      const key = previewId(this.#id, turnId, item.id);
      if ((this.#pendingApprovalCounts.get(key) ?? 0) > 0) return "pending";
      return this.#liveApprovals.get(key) ?? itemApproval(item);
    }
    return itemApproval(item);
  }

  activityDetailsItem(turnId: string, itemId: string) {
    const deltas = this.#deltas;
    const target = this.#deltaTargets.get(turnId)?.get(itemId);
    // Subscribe to the row's updates without storing the full output in the row.
    if (!target || !(deltas.get(target.seq) ?? this.main.entries[target.seq])) return;
    const item = target.items[target.index];
    return item.type === "userMessage" ||
      item.type === "commandExecution" ||
      item.type === "fileChange" ||
      item.type === "agentMail" ||
      item.type === "contextCompaction" ||
      (item.type === "functionCallOutput" && item.namespace === "context")
      ? item
      : undefined;
  }

  connect(
    id: string,
    machine: Machine,
    options: {
      started?: InitialInput["started"];
      firstOwnTurn?: string;
      familySource?: Stream;
      predecessor?: Promise<void>;
    } = {},
  ): void {
    const { started, firstOwnTurn, familySource, predecessor } = options;
    this.#id = id;
    this.#machine = machine;
    this.#selected = true;
    this.#firstOwnTurn = firstOwnTurn;
    this.#predecessor = predecessor;
    if (familySource?.machine === machine && familySource.family?.threads.includes(id)) {
      this.roster = familySource.roster;
      this.rosterLines = familySource.rosterLines;
      this.family = familySource.family;
      this.processes = familySource.processes;
      this.roles = familySource.roles;
      this.#workspaces = new Map(familySource.#workspaces);
    }
    const cacheKey = `${machine.id}:${id}`;
    const cachedHooks = this.#hooksByThread.get(cacheKey);
    // Running hooks may have finished across a subscription gap.
    if (cachedHooks) {
      this.#hooks = cachedHooks.records.filter((hook) => hook.run.status !== "running");
      this.#hookSeq = cachedHooks.sequence;
      this.#rememberHooks(cacheKey, this.#hooks);
    }
    this.#stopNotifications = machine.onNotification((n) => this.#onNotification(n));
    this.#stopApprovalRequests = machine.onServerRequest((request) =>
      this.#onApprovalRequest(request),
    );
    this.#stopOpen = machine.onOpen(() => {
      this.#clearPendingApprovals();
      this.live = [];
      this.#requests.abort();
      this.#familyActions.clear();
      this.#rosterCountsRoot = undefined;
      this.#changesRefreshToken = undefined;
      this.#changesRefreshDirty = false;
      this.#readingFamily = undefined;
      this.#subtreeRead = undefined;
      this.#requests = new AbortController();
      this.#hydration = this.#resumeRequest = undefined;
      this.#catchupNotifications = undefined;
      this.#subscribed = this.#maySubscribe = false;
      this.loadingEarlier = this.reviewLoading = this.hydrating = false;
      this.error = undefined;
      if (this.#selected) void this.refresh();
    });
    if (started && machine.connection === "open") {
      // thread/start already subscribed this connector. Resume requires a saved
      // turn, so start observing live events before submitting the first input.
      this.#subscribed = this.#maySubscribe = true;
      this.#applyThread(started.thread, {
        model: started.model,
        effort: started.reasoningEffort ?? undefined,
        serviceTier: started.serviceTier ?? undefined,
        permissionProfile: started.activePermissionProfile?.id ?? null,
        approvalPolicy: approvalPolicyValue(started.approvalPolicy),
        approvalsReviewer: started.approvalsReviewer ?? null,
        remoteWriteGuard: started.remoteWriteGuard ?? null,
      });
    } else if (machine.connection === "open") {
      void this.refresh();
    }
  }

  setSelected(selected: boolean): void {
    this.#selected = selected;
    if (selected && !this.#subscribed && this.#machine?.connection === "open") {
      void this.refresh();
    } else if (selected) {
      if (this.#rosterCountsDirty) void this.#loadRosterCounts();
      if (this.#changesRefreshDirty) void this.#requestChangesRefresh();
    }
  }

  async refresh(keepEarlier = true): Promise<void> {
    if (!this.#id || this.#machine?.connection !== "open") return;
    if (this.#hydration) return this.#hydration;
    this.hydrating = true;
    const signal = this.#requests.signal;
    const hydration = this.#hydrate(this.#id, this.#machine, signal, keepEarlier);
    this.#hydration = hydration;
    try {
      await hydration;
    } finally {
      if (this.#hydration === hydration) {
        this.#hydration = undefined;
        this.hydrating = false;
      }
    }
  }

  markDetached(): void {
    this.#subscribed = this.#maySubscribe = false;
  }

  async ensureAttached(signal?: AbortSignal): Promise<void> {
    if (this.#subscribed) return;
    if (!this.#id || this.#machine?.connection !== "open") return;
    if (signal?.aborted) throw new TransportError("Canceled.", "canceled");
    if (this.#hydration) {
      await raceAbort(this.#hydration, signal);
      if (this.#subscribed) return;
    }
    if (!this.#id || this.#machine?.connection !== "open") return;
    await raceAbort(this.refresh(), signal);
    if (signal?.aborted) throw new TransportError("Canceled.", "canceled");
    if (!this.#subscribed) {
      throw (
        this.#resumeError ??
        (this.gone
          ? new TransportError(this.gone.text, "refused", this.gone.status)
          : new TransportError("thread not found: " + this.#id, "refused"))
      );
    }
  }

  unreadEntry({ turnId, itemId, after }: UnreadPosition): Entry | undefined {
    if (after) {
      // A repeated receipt names the native client's old unread turn. Locate
      // the first completion since our previous snapshot instead.
      const first = this.#turns[0]?.completedAt;
      if (this.#turnsBackwardsCursor && first && first * 1000 > after) return;
      turnId = this.#turns.find(
        (turn) =>
          (turn.completedAt ?? 0) * 1000 > after &&
          turn.items.some((item) => item.type === "agentMessage"),
      )?.id;
    }
    let fallback: Entry | undefined;
    for (const entry of this.allTranscriptEntries) {
      if (turnId && entry.turnId !== turnId) continue;
      if (entry.kind !== "assistant" && entry.kind !== "question") continue;
      if (itemId && entry.itemId === itemId) return entry;
      // Replayed item IDs can change. Fall back to the first reply in
      // that turn, or the latest reply for cards saved without an anchor.
      if (turnId) fallback ??= entry;
      else if (!itemId) fallback = entry;
    }
    return fallback;
  }

  async earlier(): Promise<boolean> {
    const id = this.#id;
    const machine = this.#machine;
    const cursor = this.#turnsBackwardsCursor;
    if (!id || this.loadingEarlier || this.hydrating) return false;
    if (this.#hiddenEntries) {
      const previous = this.#hiddenEntries;
      this.#hiddenEntries = Math.max(0, this.#hiddenEntries - transcriptPageSize);
      this.#loadRowReceipts(this.#hiddenEntries, previous);
      return true;
    }
    if (machine?.connection !== "open" || !cursor) return false;
    const signal = this.#requests.signal;
    this.loadingEarlier = true;
    try {
      const page = await machine.request<TurnsPage>(
        "thread/turns/list",
        { threadId: id, cursor, ...earlierTurns },
        { signal },
      );
      if (signal.aborted || this.#turnsBackwardsCursor !== cursor) return false;
      const nextCursor = page.nextCursor;
      this.#turnsBackwardsCursor = nextCursor && nextCursor !== cursor ? nextCursor : undefined;
      const existingIds = new Set(this.#turns.map((t) => t.id));
      const older: Turn[] = [];
      for (let i = (page.data?.length ?? 0) - 1; i >= 0; i--) {
        const t = page.data[i];
        if (!existingIds.has(t.id)) older.push({ ...t, items: [...t.items] });
      }
      if (!older.length) {
        if (!this.#turnsBackwardsCursor) this.#rebuildMain();
        return false;
      }
      this.#turns = [...older, ...this.#turns];
      this.#rebuildMain();
      // Resolving legacy replies can remove retained rows as the page is added.
      const olderIds = new Set(older.map((turn) => turn.id));
      const pageEnd = this.main.order.findIndex((seq) => {
        const { turnId } = this.main.entries[seq];
        return !turnId || !olderIds.has(turnId);
      });
      const addedCount = pageEnd < 0 ? this.main.order.length : pageEnd;
      this.#hiddenEntries = Math.max(0, addedCount - transcriptPageSize);
      this.#loadRowReceipts(this.#hiddenEntries, addedCount);
      return true;
    } catch {
      return false;
    } finally {
      if (!signal.aborted) this.loadingEarlier = false;
    }
  }

  async #hydrate(
    id: string,
    machine: Machine,
    signal: AbortSignal,
    keepEarlier: boolean,
  ): Promise<void> {
    let catchupNotifications: ServerNotification[] | undefined;
    try {
      if (this.#predecessor) {
        await this.#predecessor;
        if (signal.aborted || machine.connection !== "open") return;
        this.#predecessor = undefined;
      }
      let thread: Thread;
      let model: string | undefined;
      let effort: string | undefined;
      let serviceTier: string | undefined;
      let permissionProfile: string | null | undefined;
      let approvalPolicy: string | null | undefined;
      let approvalsReviewer: string | null | undefined;
      let remoteWriteGuard: boolean | null | undefined;
      let turnsBackwardsCursor: string | undefined;
      let initialPage: TurnsPage | null | undefined;
      this.#resumeError = undefined;
      const sendResume = async (): Promise<ThreadResumeResponse> => {
        this.#maySubscribe = true;
        // Client cancellation cannot undo a sent resume. Let eviction wait for
        // the wire result before unsubscribing or letting this ID reopen.
        const request = machine.request<ThreadResumeResponse>("thread/resume", {
          threadId: id,
          excludeTurns: true,
          initialTurnsPage: recentTurns,
        });
        this.#resumeRequest = request;
        return request.finally(() => {
          if (this.#resumeRequest === request) this.#resumeRequest = undefined;
        });
      };
      try {
        let closedDuringResume = false;
        const stopCloseWatch = machine.onNotification((n) => {
          if (n.method === "thread/closed" && n.params.threadId === id) closedDuringResume = true;
        });
        let resumed: ThreadResumeResponse;
        try {
          try {
            resumed = await sendResume();
          } catch (err) {
            if (signal.aborted || !isThreadClosingForResume(err)) throw err;
            if (!closedDuringResume) await waitForThreadClosed(machine, id, signal);
            if (signal.aborted) return;
            resumed = await sendResume();
          }
        } finally {
          stopCloseWatch();
        }
        if (signal.aborted) return;
        this.#subscribed = true;
        thread = resumed.thread;
        model = resumed.model || thread.model || undefined;
        effort = resumed.reasoningEffort ?? thread.reasoningEffort ?? undefined;
        serviceTier = resumed.serviceTier ?? thread.serviceTier ?? undefined;
        permissionProfile = resumed.activePermissionProfile?.id ?? null;
        approvalPolicy = approvalPolicyValue(resumed.approvalPolicy);
        approvalsReviewer = resumed.approvalsReviewer ?? null;
        remoteWriteGuard = resumed.remoteWriteGuard ?? null;
        turnsBackwardsCursor = resumed.turnsBackwardsCursor ?? undefined;
        initialPage = resumed.initialTurnsPage;
      } catch (err) {
        if (signal.aborted) return;
        this.#maySubscribe = false;
        this.#resumeError = err;
        if (err instanceof TransportError && (err.status === 404 || err.status === 410)) {
          this.gone = { status: err.status, text: err.message };
          return;
        }
        const read = await machine.request<ThreadReadResponse>(
          "thread/read",
          { threadId: id, includeTurns: false },
          { signal },
        );
        thread = read.thread;
        initialPage = await machine.request<TurnsPage>(
          "thread/turns/list",
          { threadId: id, ...recentTurns },
          { signal },
        );
        model = thread.model ?? undefined;
        effort = thread.reasoningEffort ?? undefined;
        serviceTier = thread.serviceTier ?? undefined;
      }
      if (signal.aborted) return;
      this.gone = undefined;
      this.error = undefined;
      let overlap = -1;
      const retained = keepEarlier ? this.#turns : [];
      if (initialPage) {
        const newer = [...initialPage.data];
        turnsBackwardsCursor = initialPage.nextCursor ?? undefined;
        const retainedPositions = new Map(retained.map((turn, index) => [turn.id, index]));
        const first = newer.at(-1);
        overlap = first ? (retainedPositions.get(first.id) ?? -1) : -1;
        if (first && overlap < 0 && retained.length && turnsBackwardsCursor) {
          // Don't publish a gap or overwrite changes after the resume snapshot.
          // Keep the old transcript visible while joining it to the new tail.
          this.#catchupNotifications = catchupNotifications = [];
          let cursor: string | undefined = turnsBackwardsCursor;
          while (cursor) {
            let page: TurnsPage;
            try {
              page = await machine.request<TurnsPage>(
                "thread/turns/list",
                { threadId: id, cursor, ...earlierTurns },
                { signal },
              );
            } catch (err) {
              if (signal.aborted || machine.connection !== "open") return;
              // The pages fetched so far are contiguous and still usable.
              this.error = errorText(err);
              break;
            }
            if (signal.aborted) return;
            const match = page.data.findIndex((turn) => retainedPositions.has(turn.id));
            if (match >= 0) {
              overlap = retainedPositions.get(page.data[match].id)!;
              newer.push(...page.data.slice(0, match + 1));
              break;
            }
            newer.push(...page.data);
            cursor = turnsBackwardsCursor =
              page.nextCursor && page.nextCursor !== cursor ? page.nextCursor : undefined;
          }
        }
        // ES2022 has no toReversed; the copy keeps the response in wire order.
        // oxlint-disable-next-line unicorn/no-array-reverse
        thread = { ...thread, turns: newer.reverse() };
      } else if (thread.turns?.length) {
        overlap = retained.findIndex((turn) => turn.id === thread.turns[0].id);
      }
      if (overlap >= 0) {
        thread = { ...thread, turns: [...retained.slice(0, overlap), ...thread.turns] };
        turnsBackwardsCursor = this.#turnsBackwardsCursor;
      }
      this.#turnsBackwardsCursor = turnsBackwardsCursor;
      this.#applyThread(thread, {
        model,
        effort,
        serviceTier,
        permissionProfile,
        approvalPolicy,
        approvalsReviewer,
        remoteWriteGuard,
      });
      const hidden = Math.max(0, this.main.order.length - transcriptPageSize);
      this.#hiddenEntries = overlap < 0 ? hidden : Math.min(hidden, this.#hiddenEntries);
      const subtreeRoot = this.family?.threads.includes(id)
        ? this.family.root
        : (thread.parentThreadId ?? id);
      const loadedMainProcesses = threadMayHaveProcesses(thread);
      if (loadedMainProcesses) void this.#loadProcesses(id, machine);
      else this.#clearProcesses(id);
      void this.#loadSubtree(subtreeRoot, machine, signal, {
        refreshLoaded: keepEarlier,
        skipThreadId: loadedMainProcesses ? id : undefined,
      });
      void this.#loadChanges(id, machine, signal);
      this.#loadRowReceipts(
        Math.max(this.#hiddenEntries, this.main.order.length - transcriptPageSize),
      );
    } catch (err) {
      if (signal.aborted) return;
      this.error = errorText(err);
      if (err instanceof TransportError && (err.status === 404 || err.status === 410)) {
        this.gone = { status: err.status, text: err.message };
      }
    } finally {
      if (catchupNotifications && this.#catchupNotifications === catchupNotifications) {
        this.#catchupNotifications = undefined;
        if (!signal.aborted && machine.connection === "open") {
          for (const notification of catchupNotifications) this.#onNotification(notification);
        }
      }
    }
  }

  #applyThread(
    thread: Thread,
    settings: Pick<
      Session,
      | "model"
      | "effort"
      | "serviceTier"
      | "permissionProfile"
      | "approvalPolicy"
      | "approvalsReviewer"
      | "remoteWriteGuard"
    >,
  ): void {
    this.#workspaces.set(thread.id, thread.cwd);
    this.#turns = (thread.turns ?? []).map((t) => ({ ...t, items: [...t.items] }));
    this.#liveItemIds.clear();
    if (this.#hooks.some((h) => h.run.status === "running")) {
      this.#hooks = this.#hooks.filter((h) => h.run.status !== "running");
      if (this.#machine && this.#id) {
        this.#rememberHooks(`${this.#machine.id}:${this.#id}`, this.#hooks);
      }
    }
    let activeTurn: Turn | undefined;
    for (let i = this.#turns.length - 1; i >= 0; i--) {
      if (this.#turns[i].status === "inProgress") {
        activeTurn = this.#turns[i];
        break;
      }
    }
    // Full resume pages already include unfinished starts; the server
    // does not replay those separately after the snapshot.
    for (const item of activeTurn?.items ?? []) {
      if (
        item.type === "agentMessage" &&
        !item.delivery &&
        (item.ui || (item.completedAtMs == null && item === activeTurn?.items.at(-1)))
      )
        this.#liveItemIds.add(item.id);
    }
    if (this.activeTurnId !== activeTurn?.id) this.retryNotice = undefined;
    if (this.latestDelivery?.turnId) {
      const tracked = this.#turns.find((t) => t.id === this.latestDelivery?.turnId);
      if (tracked) this.#reconcileTerminalDelivery(tracked);
    }
    this.activeTurnId = activeTurn?.id;
    this.turnStartedAt = activeTurn?.startedAt != null ? activeTurn.startedAt * 1000 : undefined;
    this.lastActivityAt = Date.now();
    const status = threadStatusToStatus(thread.status);
    if (activeTurn) status.running = true;
    this.status = status;
    this.input = { stoppable: !!activeTurn || !!status.running };
    this.session = {
      thread: thread.id,
      modelProvider: thread.modelProvider,
      capabilities: thread.capabilities,
      title: thread.name || provisionalTitle(thread.preview),
      workspace: thread.cwd || undefined,
      started: thread.createdAt ? thread.createdAt * 1000 : undefined,
      model: settings.model ?? thread.model ?? this.session?.model,
      effort: settings.effort ?? thread.reasoningEffort ?? this.session?.effort,
      serviceTier: settings.serviceTier ?? thread.serviceTier ?? this.session?.serviceTier,
      permissionProfile:
        settings.permissionProfile === undefined
          ? this.session?.permissionProfile
          : settings.permissionProfile,
      approvalPolicy:
        settings.approvalPolicy === undefined
          ? this.session?.approvalPolicy
          : settings.approvalPolicy,
      approvalsReviewer:
        settings.approvalsReviewer === undefined
          ? this.session?.approvalsReviewer
          : settings.approvalsReviewer,
      remoteWriteGuard:
        settings.remoteWriteGuard === undefined
          ? this.session?.remoteWriteGuard
          : settings.remoteWriteGuard,
    };
    this.#rebuildMain();
    if (!this.roster.agents.length) {
      this.roster = { total: 1, agents: [threadToAgent(thread, 0)] };
      this.#observeRoles();
    } else if (thread.tokenUsage || thread.extra?.skills?.length) {
      const usage = thread.tokenUsage ? usageFields(thread.tokenUsage) : undefined;
      this.roster = {
        ...this.roster,
        agents: this.roster.agents.map((agent) =>
          agent.thread === thread.id
            ? {
                ...agent,
                ...usage,
                skills: thread.extra?.skills?.length ? thread.extra.skills : agent.skills,
              }
            : agent,
        ),
      };
    }
    this.jumps++;
  }

  #discoverAgent(threadId: string): void {
    if (this.#inFamily(threadId)) return;
    if (this.#subtreeRead) {
      this.#subtreeRead.add(threadId);
      return;
    }
    const root = this.family?.root ?? this.#readingFamily ?? this.#id;
    if (root && this.#machine) void this.#loadSubtree(root, this.#machine, this.#requests.signal);
  }

  async #loadSubtree(
    id: string,
    machine: Machine,
    signal: AbortSignal,
    options: { refreshLoaded?: boolean; skipThreadId?: string } = {},
  ): Promise<void> {
    this.#readingFamily = id;
    // Membership signals during this read need at most one trailing snapshot.
    const joined = new Set<string>();
    this.#subtreeRead = joined;
    try {
      const response = await machine.request<ThreadListResponse>(
        "thread/subtree/list",
        { threadId: id },
        { signal },
      );
      if (signal.aborted || this.#subtreeRead !== joined) return;
      const threads = response.data ?? [];
      for (const thread of threads) joined.delete(thread.id);
      if (joined.size) return;
      if (!threads.length) return;
      const root = threads.find((t) => !t.parentThreadId) ?? threads[0];
      const previous = new Set(this.family?.threads ?? [this.#id]);
      this.family = { root: root.id, threads: threads.map((t) => t.id) };
      if (this.#rosterCountsRoot !== root.id) void this.#loadRosterCounts(root.id);
      this.#workspaces = new Map(threads.map((thread) => [thread.id, thread.cwd]));
      this.processes = this.processes.filter((process) => this.#inFamily(process.threadId));
      for (const thread of threads) {
        if (!threadMayHaveProcesses(thread)) {
          this.#clearProcesses(thread.id);
          continue;
        }
        if (
          thread.id !== options.skipThreadId &&
          (!previous.has(thread.id) || options.refreshLoaded)
        ) {
          void this.#loadProcesses(thread.id, machine);
        }
      }
      const prevByThread = new Map(
        this.roster.agents.filter((a) => a.thread).map((a) => [a.thread!, a]),
      );
      const agents = threads.map((t) => {
        const next = threadToAgent(t, t.id === root.id ? 0 : 1);
        if (this.#familyActions.has(t.id)) next.activity = this.#familyActions.get(t.id);
        const prev = prevByThread.get(t.id);
        if (!prev) return next;
        return {
          ...next,
          skills:
            prev.skills && next.skills
              ? [...new Set([...prev.skills, ...next.skills])]
              : (prev.skills ?? next.skills),
          inputTokens: prev.inputTokens ?? next.inputTokens,
          cachedInputTokens: prev.cachedInputTokens ?? next.cachedInputTokens,
          outputTokens: prev.outputTokens ?? next.outputTokens,
          reasoningOutputTokens: prev.reasoningOutputTokens ?? next.reasoningOutputTokens,
          usagePartial: prev.usagePartial ?? next.usagePartial,
          cost: prev.cost ?? next.cost,
          costPartial: prev.costPartial ?? next.costPartial,
          tps: prev.tps ?? next.tps,
          work: prev.work ?? next.work,
          workSince: prev.workSince ?? next.workSince,
          lastResponse: prev.lastResponse ?? next.lastResponse,
          lastCompleted: prev.lastCompleted ?? next.lastCompleted,
          turns: prev.turns ?? next.turns,
          roundtrips: prev.roundtrips ?? next.roundtrips,
          roundtripsPartial: prev.roundtripsPartial ?? next.roundtripsPartial,
          context: next.context ?? prev.context,
          window: next.window ?? prev.window,
          contextEstimated: next.contextEstimated ?? prev.contextEstimated,
        };
      });
      this.roster = { total: agents.length, agents };
      this.#observeRoles();
    } catch {
      // Subtree listing is optional for single-agent threads.
    } finally {
      if (this.#subtreeRead === joined) {
        this.#subtreeRead = undefined;
        if (!signal.aborted && joined.size) void this.#loadSubtree(id, machine, signal, options);
      }
    }
  }

  async #loadRosterCounts(familyRoot = this.#rosterCountsRoot): Promise<void> {
    this.#rosterCountsRoot = familyRoot;
    this.#rosterCountsDirty = true;
    if (!this.#selected || this.#rosterCountRead) return;
    this.#rosterCountRead = true;
    try {
      while (this.#selected && this.#rosterCountsDirty) {
        this.#rosterCountsDirty = false;
        const root = this.#rosterCountsRoot;
        const signal = this.#requests.signal;
        if (!root || !this.#machine || signal.aborted) continue;
        try {
          const response = await this.#machine.request<ThreadChangesReadResponse>(
            "thread/changes/read",
            { threadId: root, callerCountsOnly: true },
            { signal },
          );
          if (!signal.aborted && this.#rosterCountsRoot === root) {
            this.rosterLines = Object.fromEntries(
              (response.callers ?? []).map((row) => [
                row.threadId,
                { Added: row.additions, Removed: row.deletions },
              ]),
            );
          }
        } catch {
          // Keep the last confirmed counts when the change store is unavailable.
        }
      }
    } finally {
      this.#rosterCountRead = false;
    }
  }

  #callerName(id: string): string {
    return this.roster.agents.find((agent) => agent.thread === id)?.name ?? id;
  }

  selectChangeCaller(caller: string): void {
    if (this.reviewCaller === caller || !this.#id || !this.#machine) return;
    this.reviewCaller = caller;
    void this.#loadChanges(this.#id, this.#machine, this.#requests.signal);
  }

  async readReview(
    ids: string[],
    demand: AbortSignal,
    cursor?: string,
    capturePath?: string,
  ): Promise<ReviewPage> {
    const machine = this.#machine;
    const threadId = this.#id;
    if (!machine || !threadId) throw new Error("Open a thread first.");
    const signal = AbortSignal.any([demand, this.#requests.signal]);
    const files: ReviewedFile[] = [];
    const seen = new Set<string>();
    let size = 0;
    // A capture can span pages. Never display a fragment as a complete edit.
    do {
      if (cursor && seen.has(cursor)) throw new Error("Repeated change page.");
      if (cursor) seen.add(cursor);
      const response: ThreadChangesReadResponse = await machine.request(
        "thread/changes/read",
        {
          threadId,
          changeIds: ids,
          ...allChangeScopes,
          ...(capturePath ? { paths: [capturePath], perCapture: true } : {}),
          limit: changesPageSize,
          cursor,
        },
        { signal },
      );
      signal.throwIfAborted();
      const page = changesToReview(response, "", (id) => this.#callerName(id));
      for (const file of page.files) {
        // A source path can resolve to a normalized move at the destination.
        // The server scopes both endpoints; join fragments by capture and path.
        size += file.diff.Diff.length;
        if (size > 64 * 1024 * 1024) throw new Error("Change history is too large to display.");
        const last = files.at(-1);
        if (
          capturePath &&
          last?.path === file.path &&
          last.origins[0]?.Change === file.origins[0]?.Change
        ) {
          last.diff.Diff += file.diff.Diff;
        } else files.push(file);
      }
      cursor = response.nextCursor ?? undefined;
      if (!capturePath) break;
    } while (cursor);
    return { files, cursor };
  }

  async moreChanges(demand?: AbortSignal): Promise<void> {
    const id = this.#id;
    const machine = this.#machine;
    const cursor = this.reviewCursor;
    const current = this.review;
    if (!id || !machine || !cursor || !current || this.reviewLoading) return;
    const revision = this.#reviewRevision;
    this.reviewLoading = true;
    this.reviewError = undefined;
    try {
      const signal = demand
        ? AbortSignal.any([demand, this.#requests.signal])
        : this.#requests.signal;
      const response = await machine.request<ThreadChangesReadResponse>(
        "thread/changes/read",
        {
          threadId: id,
          callerThreadId: this.reviewCaller || null,
          ...allChangeScopes,
          limit: changesPageSize,
          cursor,
        },
        { signal },
      );
      if (signal.aborted || revision !== this.#reviewRevision) return;
      const page = changesToReview(response, current.caller, (thread) => this.#callerName(thread));
      const mergedPaths = Array.from(
        new Set([
          ...(current.filePaths ?? current.files.map((file) => file.path)),
          ...page.files.map((file) => file.path),
        ]),
      );
      this.review = {
        ...current,
        filePaths: mergedPaths,
        files: [...current.files, ...page.files],
      };
      this.reviewCursor = response.nextCursor ?? undefined;
    } catch (error) {
      if (!demand?.aborted && revision === this.#reviewRevision)
        this.reviewError = errorText(error);
    } finally {
      if (revision === this.#reviewRevision) this.reviewLoading = false;
    }
  }

  retryChanges(): void {
    if (!this.#id || !this.#machine) return;
    if (this.reviewCursor) void this.moreChanges();
    else void this.#loadChanges(this.#id, this.#machine, this.#requests.signal);
  }

  refreshChanges(): void {
    void this.#requestChangesRefresh();
  }

  async #requestChangesRefresh(): Promise<void> {
    this.#changesRefreshDirty = true;
    if (!this.#selected || this.#changesRefreshToken) return;
    const token = Symbol();
    this.#changesRefreshToken = token;
    try {
      while (this.#selected && this.#changesRefreshDirty && this.#changesRefreshToken === token) {
        this.#changesRefreshDirty = false;
        const id = this.#id;
        const machine = this.#machine;
        const signal = this.#requests.signal;
        if (!id || !machine || signal.aborted) break;
        await this.#loadChanges(id, machine, signal);
      }
    } finally {
      if (this.#changesRefreshToken === token) this.#changesRefreshToken = undefined;
    }
  }

  onSavedFile(listener: SavedFileListener): () => void {
    this.#savedFile = listener;
    return () => {
      if (this.#savedFile === listener) this.#savedFile = undefined;
    };
  }

  #publishReview(overview: SavedReview, response: ThreadChangesReadResponse): void {
    const paths = overview.filePaths ?? [];
    // Hydration establishes a baseline. A newly started thread may receive
    // its first review through thread/changes/updated.
    const listener =
      (this.review || this.#changesRefreshToken) && this.#savedFile?.needsCheck()
        ? this.#savedFile
        : undefined;
    const previous = this.#reviewSequence;
    const fresh = new Map<string, number>();
    for (const origin of response.changes) {
      if (origin.sequence > previous) {
        this.#reviewSequence = Math.max(this.#reviewSequence, origin.sequence);
        if (listener) {
          for (const path of origin.paths)
            fresh.set(resolveCommandPath(path, origin.workspace), origin.sequence);
        }
      }
    }
    if (listener) {
      // The first page lists every composed path, even with the inspector closed.
      // New captures can recreate a file already in that list.
      const known = new Set(this.reviewOverview.filePaths);
      const deleted = new Set(
        overview.files.filter((file) => file.status === "D").map((file) => file.path),
      );
      for (const path of paths) {
        if (!deleted.has(path) && (!known.has(path) || fresh.has(path)))
          listener.saved(path, fresh.get(path));
      }
    }
    this.reviewOverview = {
      fileCount: overview.fileCount,
      filePaths: paths,
      callers: overview.callers,
      counts: overview.counts,
    };
  }

  async #loadChanges(id: string, machine: Machine, signal: AbortSignal): Promise<void> {
    const revision = ++this.#reviewRevision;
    const caller = this.reviewCaller;
    this.reviewLoading = true;
    this.reviewCursor = undefined;
    this.reviewError = undefined;
    try {
      const [response, overviewResponse] = await Promise.all([
        machine.request<ThreadChangesReadResponse>(
          "thread/changes/read",
          {
            threadId: id,
            callerThreadId: caller || null,
            includeTurns: true,
            ...allChangeScopes,
            limit: changesPageSize,
          },
          { signal },
        ),
        caller
          ? machine
              .request<ThreadChangesReadResponse>(
                "thread/changes/read",
                {
                  threadId: id,
                  callerThreadId: null,
                  ...allChangeScopes,
                  limit: 1,
                },
                { signal },
              )
              .catch(() => undefined)
          : Promise.resolve(undefined),
      ]);
      if (signal.aborted || revision !== this.#reviewRevision) return;
      const review = changesToReview(response, caller, (thread) => this.#callerName(thread));
      if (!caller) {
        this.#publishReview(review, response);
      } else if (overviewResponse) {
        const overview = changesToReview(overviewResponse, "", (thread) =>
          this.#callerName(thread),
        );
        this.#publishReview(overview, overviewResponse);
      }
      this.review = review;
      this.reviewCursor = response.nextCursor ?? undefined;
    } catch (error) {
      if (!signal.aborted && revision === this.#reviewRevision) this.reviewError = errorText(error);
    } finally {
      if (!signal.aborted && revision === this.#reviewRevision) this.reviewLoading = false;
    }
  }

  // Saved Diff composes files across commands. The transcript instead needs the
  // original operation receipts, limited to this thread's newly shown activity rows.
  #loadRowReceipts(start: number, end?: number): void {
    const id = this.#id;
    const machine = this.#machine;
    if (!id || machine?.connection !== "open") return;
    const items: ReceiptTarget[] = [];
    for (const seq of this.main.order.slice(start, end)) {
      const { turnId, itemId, running } = this.main.entries[seq];
      if (!turnId || !itemId || running || this.#editReceipts.has(previewId(id, turnId, itemId)))
        continue;
      const target = this.#deltaTargets.get(turnId)?.get(itemId);
      const item = target?.items[target.index];
      const command = item?.type === "commandExecution";
      if (item && (command || retainedFileChange(item))) items.push({ turnId, item });
    }
    if (items.length) void this.#loadEditReceipts(id, machine, this.#requests.signal, items);
  }

  async #loadEditReceipts(
    id: string,
    machine: Machine,
    signal: AbortSignal,
    items: readonly ReceiptTarget[],
    replace = false,
  ): Promise<void> {
    const targets = new Map(
      items.map(({ turnId, item }) => [previewId(id, turnId, item.id), item]),
    );
    const published = new Map<string, Receipt[]>();
    const publish = (key: string, values: Value[]) => this.#editReceipts.set(key, values);
    const seenCursors = new Set<string>();
    let cursor: string | undefined;
    try {
      do {
        const page: ThreadChangesReadResponse = await machine.request(
          "thread/changes/read",
          {
            threadId: id,
            receiptItemIds: items.map(({ item }) => item.id),
            ...allChangeScopes,
            limit: receiptPageSize,
            cursor,
          },
          { signal },
        );
        if (signal.aborted) return;
        const origins = new Map(page.changes.map((origin) => [origin.changeId, origin]));
        const updated = new Map<string, Receipt[]>();
        for (const file of page.files) {
          if (file.changeIds?.length !== 1) continue;
          const origin = origins.get(file.changeIds[0]);
          if (origin?.threadId !== id || !origin.turnId || !origin.itemId) continue;
          const key = previewId(id, origin.turnId, origin.itemId);
          const item = targets.get(key);
          if (!item) continue;
          if (replace && file.status !== "D")
            this.#savedFile?.saved(file.absolutePath, origin.sequence);
          let rows = updated.get(key);
          if (!rows) updated.set(key, (rows = []));
          rows.push(editReceipt(key, item, origin.sequence, file, origin.workspace ?? ""));
        }
        for (const [key, rows] of updated) {
          // A live completion's receipt wins over a concurrent hydration snapshot.
          const previous = published.get(key);
          if ((!replace || previous) && this.#captures.items.get(key) !== previous) continue;
          published.set(key, this.#captures.update(key, rows, publish, previous));
        }
        cursor = page.nextCursor ?? undefined;
        if (cursor && seenCursors.has(cursor)) return;
        if (cursor) seenCursors.add(cursor);
      } while (cursor);
      for (const key of targets.keys()) {
        if (!published.has(key) && (replace || !this.#editReceipts.has(key)))
          this.#captures.update(key, [], publish);
      }
    } catch {
      // Unavailable receipt data does not replace the command or the Saved Diff state.
    }
  }

  #inFamily(id: string): boolean {
    return id === this.#id || !!this.family?.threads.includes(id);
  }

  #showsEdit(thread: string): boolean {
    return thread === this.#id || (this.#id === this.family?.root && this.#inFamily(thread));
  }

  #discardDrafts(thread: string, turn: string): void {
    this.live = this.live.filter(
      (edit) => edit.Thread !== thread || edit.Turn !== turn || edit.Complete,
    );
  }

  async #settlePreview(
    thread: string,
    turn: string,
    item: string,
    machine: Machine,
    itemType: "commandExecution" | "fileChange",
  ): Promise<void> {
    const key = previewId(thread, turn, item);
    const preview = this.live.find((edit) => edit.ID === key);
    if (!preview || preview.Withdrawn) return;
    if (!preview.Complete) {
      this.live = this.live.filter((edit) => edit !== preview);
      return;
    }
    // Only the patch stream can finish an edit. A matching receipt may
    // provide a link while the completed preview is still on screen.
    if (preview.Settling !== undefined) return;
    const pending = { ...preview, Settling: true };
    this.live = this.live.map((edit) => (edit === preview ? pending : edit));
    const signal = this.#requests.signal;
    let savedPath: string | undefined;
    let status = preview.Status;
    try {
      const response = await machine.request<ThreadChangesReadResponse>(
        "thread/changes/read",
        { threadId: thread, itemId: item, ...allChangeScopes, limit: 4 },
        { signal },
      );
      if (
        response.changes.some(
          (origin) =>
            origin.threadId === thread && origin.turnId === turn && origin.itemId === item,
        )
      ) {
        const file = response.files[0];
        savedPath = file?.absolutePath ?? file?.path;
        if (response.nextCursor) status = "More in Saved Diff";
      }
    } catch {
      if (itemType === "commandExecution") status = "Saved Diff could not be read";
    }
    if (signal.aborted) return;
    this.live = this.live.map((edit) =>
      edit === pending ? { ...edit, Settling: false, SavedPath: savedPath, Status: status } : edit,
    );
    if (savedPath) void this.#requestChangesRefresh();
  }

  #clearProcesses(threadId: string): void {
    this.#processReads.delete(threadId);
    if (this.processes.some((process) => process.threadId === threadId)) {
      this.processes = this.processes.filter((process) => process.threadId !== threadId);
    }
  }

  async #loadProcesses(threadId: string, machine: Machine, change?: ProcessChange): Promise<void> {
    const signal = this.#requests.signal;
    const revision = Symbol();
    this.#processReads.set(threadId, revision);
    const current = () =>
      !signal.aborted && this.#processReads.get(threadId) === revision && this.#inFamily(threadId);
    let processes: BackgroundTerminal[] = [];
    try {
      let request = change && processChangeReads.get(change);
      if (!request) {
        // One connector notification can reach several warm family views.
        // Share its read without letting any one view's eviction cancel it.
        request = machine.request<BackgroundTerminalsPage>(
          "thread/backgroundTerminals/list",
          { threadId },
          { signal: change ? undefined : signal },
        );
        if (change) processChangeReads.set(change, request);
      }
      const page = await request;
      processes = page.data.map((process) => ({ ...process, threadId }));
    } catch (error) {
      const rpcError = error instanceof TransportError ? error.rpcError : undefined;
      if (
        rpcError?.code !== -32600 ||
        rpcError.data?.reason !== "threadNotLoaded" ||
        rpcError.data.threadId !== threadId
      )
        return;
    }
    if (current()) {
      this.processes = [
        ...this.processes.filter((process) => process.threadId !== threadId),
        ...processes,
      ];
    }
  }

  async stopProcess(process: BackgroundTerminal): Promise<string | undefined> {
    const machine = this.#machine;
    if (!machine || !this.#inFamily(process.threadId)) return;
    const { threadId, processId, turnId, itemId } = process;
    try {
      const response = await machine.request<{ terminated: boolean }>(
        "thread/backgroundTerminals/terminate",
        { threadId, processId, invocation: { turnId, itemId } },
        { signal: this.#requests.signal },
      );
      if (machine === this.#machine && this.#inFamily(threadId))
        void this.#loadProcesses(threadId, machine);
      if (!response.terminated) return "The selected process is no longer running.";
    } catch (error) {
      return errorText(error, true);
    }
  }

  #onApprovalRequest(request: ServerRequest): void {
    switch (request.method) {
      case "item/commandExecution/requestApproval":
      case "item/fileChange/requestApproval":
      case "shellGuard/requestApproval": {
        const { threadId, turnId, itemId } = request.params;
        if (threadId === this.#id && turnId && itemId) {
          this.#addPendingApproval(request.id, previewId(threadId, turnId, itemId));
        }
        break;
      }
    }
  }

  #onNotification(notification: ServerNotification): void {
    const id = this.#id;
    const machine = this.#machine;
    if (!id || !machine) return;
    // Terminal refreshes are independent of transcript catch-up. Do not replay
    // one after reconnect has already requested a fresh process list.
    if (notification.method === "thread/backgroundTerminals/changed") {
      if (this.#inFamily(notification.params.threadId))
        void this.#loadProcesses(notification.params.threadId, machine, notification);
      return;
    }
    if (
      this.#catchupNotifications &&
      "threadId" in notification.params &&
      notification.params.threadId === id
    ) {
      this.#catchupNotifications.push(notification);
      return;
    }
    if (
      "threadId" in notification.params &&
      notification.params.threadId === id &&
      (notification.method.startsWith("item/") ||
        notification.method === "thread/activity/updated" ||
        notification.method === "thread/tokenUsage/updated" ||
        notification.method === "turn/started")
    ) {
      this.lastActivityAt = Date.now();
    }
    switch (notification.method) {
      case "serverRequest/resolved":
        if (notification.params.threadId === id) {
          this.#deletePendingApproval(notification.params.requestId);
        }
        break;
      case "item/approval/updated": {
        const { threadId, turnId, itemId, approval } = notification.params;
        if (threadId === id) this.#liveApprovals.set(previewId(id, turnId, itemId), approval);
        break;
      }
      case "thread/started": {
        const started: Thread = notification.params.thread;
        const parent = started.parentThreadId;
        if (
          parent &&
          (parent === id || parent === this.family?.root || this.family?.threads.includes(parent))
        ) {
          const rootId = this.family?.root ?? parent;
          const threads = this.family?.threads ?? [rootId];
          const added = !threads.includes(started.id);
          if (added) {
            this.#subtreeRead?.add(started.id);
            this.family = { root: rootId, threads: [...threads, started.id] };
            this.#workspaces.set(started.id, started.cwd);
            if (
              typeof started.extra?.backgroundTerminalCount === "number" &&
              started.extra.backgroundTerminalCount > 0
            ) {
              void this.#loadProcesses(started.id, machine);
            }
          }
          const nextAgent = threadToAgent(started, 1);
          if (this.#familyActions.has(started.id))
            nextAgent.activity = this.#familyActions.get(started.id);
          const existingIdx = this.roster.agents.findIndex((a) => a.thread === started.id);
          const agents =
            existingIdx >= 0
              ? this.roster.agents.map((a, idx) => (idx === existingIdx ? nextAgent : a))
              : [...this.roster.agents, nextAgent];
          this.roster = { total: agents.length, agents };
          this.#observeRoles();
        }
        break;
      }
      case "thread/closed": {
        const { threadId } = notification.params;
        if (threadId === id) this.#subscribed = this.#maySubscribe = false;
        this.live = this.live.filter((edit) => edit.Thread !== threadId);
        this.#familyActions.delete(threadId);
        this.#processReads.delete(threadId);
        this.processes = this.processes.filter((process) => process.threadId !== threadId);
        break;
      }
      case "thread/archived":
      case "thread/deleted": {
        if (notification.params.threadId === id) this.#subscribed = false;
        break;
      }
      case "thread/status/changed": {
        const targetId = notification.params.threadId;
        if (notification.params.status.type === "notLoaded") this.#clearProcesses(targetId);
        if (targetId === id) {
          const status = threadStatusToStatus(notification.params.status);
          this.status = status;
          this.input = { ...this.input, stoppable: !!status.running || !!this.activeTurnId };
        }
        if (this.roster.agents.some((a) => a.thread === targetId)) {
          this.roster = {
            ...this.roster,
            agents: this.roster.agents.map((a) =>
              a.thread === targetId
                ? { ...a, state: threadStatusToAgentState(notification.params.status) }
                : a,
            ),
          };
        }
        break;
      }
      case "thread/name/updated": {
        if (notification.params.threadId !== id || !this.session) return;
        this.session = {
          ...this.session,
          title: notification.params.threadName || this.session.title,
        };
        break;
      }
      case "thread/settings/updated": {
        const { threadId, threadSettings: settings } = notification.params;
        if (settings.cwd && (threadId === id || this.#workspaces.has(threadId)))
          this.#workspaces.set(threadId, settings.cwd);
        if (threadId !== id || !this.session) return;
        this.session = {
          ...this.session,
          workspace: settings.cwd || this.session.workspace,
          model: settings.model || this.session.model,
          effort: settings.effort ?? undefined,
          serviceTier: settings.serviceTier ?? undefined,
          permissionProfile: settings.activePermissionProfile?.id ?? null,
          approvalPolicy: approvalPolicyValue(settings.approvalPolicy),
          approvalsReviewer:
            settings.approvalsReviewer === undefined
              ? this.session.approvalsReviewer
              : settings.approvalsReviewer,
          remoteWriteGuard: settings.remoteWriteGuard ?? null,
        };
        break;
      }
      case "thread/tokenUsage/updated": {
        const targetId = notification.params.threadId;
        const matchesMain = targetId === id;
        const matchesRoster = this.roster.agents.some((a) => a.thread === targetId);
        if (!matchesMain && !matchesRoster) return;
        const usage = usageFields(notification.params.tokenUsage);
        this.roster = {
          ...this.roster,
          agents: this.roster.agents.map((a) =>
            a.thread === targetId || (matchesMain && !a.thread && a.name === "/root")
              ? {
                  ...a,
                  ...usage,
                  turns: usage.turns ?? a.turns,
                  context: usage.context ?? a.context,
                  window: usage.window ?? a.window,
                  contextEstimated:
                    usage.context != null ? usage.contextEstimated : a.contextEstimated,
                }
              : a,
          ),
        };
        break;
      }
      case "thread/activity/updated": {
        const { rootThreadId, threadId, activity } = notification.params;
        if (rootThreadId !== (this.family?.root ?? this.#readingFamily ?? id)) return;
        this.#familyActions.set(threadId, activity);
        // Family notifications reach us even without the parent's transcript.
        this.#discoverAgent(threadId);
        this.roster = {
          ...this.roster,
          agents: this.roster.agents.map((agent) =>
            agent.thread === threadId ? { ...agent, activity } : agent,
          ),
        };
        break;
      }
      case "thread/changes/updated": {
        const { rootThreadId, threadId } = notification.params;
        const familyRoot = this.family?.root ?? this.#readingFamily ?? id;
        if (rootThreadId === familyRoot || threadId === id) {
          void this.#loadRosterCounts(rootThreadId);
        }
        if (this.#showsEdit(threadId)) {
          void this.#requestChangesRefresh();
        }
        break;
      }
      case "thread/skills/updated": {
        const { threadId, names } = notification.params;
        this.roster = {
          ...this.roster,
          agents: this.roster.agents.map((agent) =>
            agent.thread === threadId
              ? { ...agent, skills: [...new Set([...(agent.skills ?? []), ...names])] }
              : agent,
          ),
        };
        break;
      }
      case "error": {
        const { threadId, turnId, error, willRetry } = notification.params;
        this.#discardDrafts(threadId, turnId);
        if (threadId === id && turnId === this.activeTurnId) {
          this.retryNotice = willRetry ? error.message : undefined;
        }
        if (
          threadId === id &&
          this.latestDelivery?.itemId &&
          this.latestDelivery.turnId === turnId
        ) {
          this.latestDelivery = {
            ...this.latestDelivery,
            state: "failed",
            error: error.message,
            terminal: !willRetry || this.latestDelivery.terminal,
          };
        }
        break;
      }
      case "turn/started": {
        const targetId = notification.params.threadId;
        const matchesMain = targetId === id;
        const matchesRoster = this.roster.agents.some((a) => a.thread === targetId);
        if (!matchesMain && !matchesRoster) return;
        const turn = notification.params.turn;
        this.live = this.live.filter((edit) => edit.Thread !== targetId || edit.Turn === turn.id);
        const startedAt = turn.startedAt == null ? undefined : turn.startedAt * 1000;
        if (matchesMain) {
          this.retryNotice = undefined;
          this.activeTurnId = turn.id;
          this.turnStartedAt = startedAt ?? Date.now();
          this.status = {
            ...this.status,
            running: true,
            text: "Working",
            failure: undefined,
            alert: false,
          };
          this.input = { ...this.input, stoppable: true };
          this.#upsertTurn(turn);
          this.#rebuildMain();
        }
        this.roster = {
          ...this.roster,
          agents: this.roster.agents.map((a) =>
            a.thread === targetId || (matchesMain && !a.thread && a.name === "/root")
              ? {
                  ...a,
                  state: "working",
                  workSince: startedAt,
                }
              : a,
          ),
        };
        break;
      }
      case "turn/delivery/updated": {
        const { threadId, turnId, status } = notification.params;
        if (threadId !== id) return;
        const current = this.latestDelivery;
        if (!current?.itemId || current.terminal || current.turnId !== turnId) return;
        if (status === "delivered" && (current.state === "sent" || current.state === "failed")) {
          this.latestDelivery = { ...current, state: "delivered", error: undefined };
        } else if (status === "read") {
          this.#advanceDeliveryRead(turnId);
        }
        break;
      }
      case "turn/completed": {
        const targetId = notification.params.threadId;
        const turn = notification.params.turn;
        const matchesMain = targetId === id;
        const matchesRoster = this.roster.agents.some((a) => a.thread === targetId);
        if (!matchesMain && !matchesRoster) return;
        this.#discardDrafts(targetId, turn.id);
        const elapsed =
          turn.durationMs != null
            ? Math.max(0, Number(turn.durationMs))
            : turn.startedAt != null && turn.completedAt != null
              ? Math.max(0, (turn.completedAt - turn.startedAt) * 1000)
              : undefined;
        const failed = turn.status === "failed";
        if (matchesMain) {
          this.#reconcileTerminalDelivery(turn);
          if (this.activeTurnId === turn.id) {
            this.activeTurnId = undefined;
            this.turnStartedAt = undefined;
            this.retryNotice = undefined;
          }
          this.status = {
            running: false,
            alert: failed,
            completed: elapsed,
            failure: turn.error?.message,
            text: failed ? "Failed" : turn.status === "interrupted" ? "Interrupted" : undefined,
          };
          this.input = { ...this.input, stoppable: false };
          this.#upsertTurn(turn);
          this.#liveItemIds.clear();
          if (this.#hooks.some((h) => h.run.status === "running" && h.turnId === turn.id)) {
            this.#hooks = this.#hooks.filter(
              (h) => !(h.run.status === "running" && h.turnId === turn.id),
            );
            this.#rememberHooks(`${machine.id}:${id}`, this.#hooks);
          }
          this.#rebuildMain();
        }
        this.roster = {
          ...this.roster,
          agents: this.roster.agents.map((a) =>
            a.thread === targetId || (matchesMain && !a.thread && a.name === "/root")
              ? {
                  ...a,
                  state: failed ? "error" : "idle",
                  workSince: undefined,
                  activity: undefined,
                }
              : a,
          ),
        };
        break;
      }
      case "hook/started":
      case "hook/completed": {
        if (notification.params.threadId !== id) return;
        this.#upsertHook(
          notification.method === "hook/started",
          notification.params.turnId ?? null,
          notification.params.run,
        );
        this.#rebuildMain();
        break;
      }
      case "item/started":
      case "item/completed": {
        const targetId = notification.params.threadId;
        const started = notification.method === "item/started";
        const { item, turnId } = notification.params;
        if (
          !started &&
          item.type === "subAgentActivity" &&
          item.kind === "started" &&
          this.#inFamily(targetId)
        ) {
          this.#discoverAgent(item.agentThreadId);
        }
        if (
          !started &&
          this.#showsEdit(targetId) &&
          ((item.type === "commandExecution" && item.status !== "inProgress") ||
            item.type === "fileChange")
        ) {
          void this.#settlePreview(targetId, turnId, item.id, machine, item.type);
        }
        if (targetId !== id) return;
        if (
          this.retryNotice &&
          turnId === this.activeTurnId &&
          (item.type === "agentMessage" ||
            item.type === "reasoning" ||
            (started &&
              ([
                "webSearch",
                "fileChange",
                "imageView",
                "projectSwitch",
                "titleChange",
                "imageGeneration",
                "mcpToolCall",
                "collabAgentToolCall",
                "dynamicToolCall",
              ].includes(item.type) ||
                (item.type === "commandExecution" && item.source !== "userShell"))))
        ) {
          this.retryNotice = undefined;
        }
        if (started && item.type !== "userMessage") {
          this.#advanceDeliveryRead(turnId);
        }
        const agent = this.roster.agents.find((a) => a.thread === targetId);
        if (!itemToEntry(item, 0, 0, turnId, agent?.name, started, targetId)) return;
        if (started) {
          this.#liveItemIds.add(notification.params.item.id);
        } else {
          this.#liveItemIds.delete(notification.params.item.id);
        }
        this.#upsertItem(notification.params.turnId, notification.params.item);
        this.#rebuildMain();
        if (!started && item.type === "fileChange" && item.status === "completed") {
          for (const { path, kind } of item.changes) {
            if (kind.type === "delete") continue;
            const target = kind.type === "update" && kind.move_path ? kind.move_path : path;
            this.#savedFile?.saved(resolveCommandPath(target, this.session?.workspace));
          }
        }
        if (
          !started &&
          ((item.type === "commandExecution" && item.status !== "inProgress") ||
            retainedFileChange(item))
        )
          void this.#loadEditReceipts(id, machine, this.#requests.signal, [{ turnId, item }], true);
        if (
          notification.params.item.type === "collabAgentToolCall" &&
          (notification.params.item.tool === "spawnAgent" ||
            notification.params.item.tool === "resumeAgent" ||
            notification.params.item.tool === "closeAgent")
        ) {
          void this.#loadSubtree(this.family?.root ?? id, machine, this.#requests.signal);
        }
        break;
      }
      case "item/agentMessage/delta": {
        if (notification.params.threadId !== id) return;
        if (notification.params.turnId === this.activeTurnId) this.retryNotice = undefined;
        const { turnId, itemId, delta, ui } = notification.params;
        if (ui && !this.#liveItemIds.has(itemId)) return;
        this.#appendItemDelta(turnId, itemId, (item) => {
          if (item.type !== "agentMessage") return item;
          const tail = patchUi(item.ui, notification.params, () => void this.refresh());
          if (!delta && tail === item.ui) return item;
          return { ...item, ...(delta ? appendReply(item, delta) : {}), ui: tail };
        });
        break;
      }
      case "item/commandExecution/outputDelta": {
        if (notification.params.threadId !== id) return;
        this.#appendItemDelta(notification.params.turnId, notification.params.itemId, (item) => {
          if (item.type === "commandExecution")
            return {
              ...item,
              aggregatedOutput: (item.aggregatedOutput ?? "") + notification.params.delta,
            };
          return item;
        });
        break;
      }
      case "item/reasoning/summaryTextDelta": {
        if (notification.params.threadId !== id) return;
        this.#appendItemDelta(notification.params.turnId, notification.params.itemId, (item) => {
          if (item.type !== "reasoning") return item;
          const summary = [...item.summary];
          const idx = notification.params.summaryIndex;
          while (summary.length <= idx) summary.push("");
          summary[idx] += notification.params.delta;
          return { ...item, summary };
        });
        break;
      }
      case "item/reasoning/summaryPartAdded":
      case "item/codeMode/inputDelta": {
        if (notification.params.threadId !== id) return;
        this.#advanceDeliveryRead(notification.params.turnId);
        break;
      }
      case "item/fileChange/patchUpdated": {
        const { threadId, turnId, itemId, changes, complete } = notification.params;
        if (!this.#showsEdit(threadId)) return;
        const key = previewId(threadId, turnId, itemId);
        const previous = this.live.find((edit) => edit.ID === key);
        if (!changes.length) {
          if (previous) {
            this.live = this.live.map((edit) =>
              edit === previous ? { ...edit, Files: [], Withdrawn: true } : edit,
            );
          }
          return;
        }
        if (previous?.Complete || (complete && (!previous || previous.Withdrawn))) return;
        if (threadId === id) {
          if (turnId !== this.activeTurnId) return;
          const target = this.#deltaTargets.get(turnId)?.get(itemId);
          const item = target?.items[target.index];
          if (
            (item?.type === "fileChange" || item?.type === "commandExecution") &&
            item.status !== "inProgress"
          )
            return;
        }
        const preview: Preview = {
          ID: key,
          Thread: threadId,
          Turn: turnId,
          Caller: this.#callerName(threadId),
          Workspace: this.#workspaces.get(threadId) ?? "",
          Status: "",
          Tool: "Edit",
          Complete: complete,
          Files: changes.map((change) => ({
            ...previewFile(change),
            Diff: nativePatchDiff(change.kind.type, change.diff),
          })),
        };
        this.live = [...this.live.filter((edit) => edit !== previous), preview].slice(-16);
        break;
      }
      case "turn/diff/updated": {
        if (!this.#showsEdit(notification.params.threadId)) return;
        void this.#requestChangesRefresh();
        break;
      }
      case "thread/reverted": {
        if (notification.params.threadId !== id) return;
        this.live = [];
        this.latestDelivery = undefined;
        // A revert can arrive while the previous snapshot is still in flight.
        const pending = this.#hydration;
        const signal = this.#requests.signal;
        if (!pending) void this.refresh(false);
        else
          void pending.then(() => {
            if (!signal.aborted) void this.refresh(false);
          });
        break;
      }
      default:
        break;
    }
  }

  #rebuildMain(): void {
    const first = this.#firstOwnTurn
      ? this.#turns.findIndex((turn) => turn.id === this.#firstOwnTurn)
      : -1;
    if (first >= 0) {
      this.#turns = this.#turns.slice(first);
      this.#turnsBackwardsCursor = undefined;
    }
    this.#deltaTargets.clear();
    const published = new Set<string>();
    let boundDelivery: { itemId: string; turn: Turn } | undefined;
    const main = buildFeed(this.#turns, this.#id, this.#liveItemIds, this.#hooks, {
      itemRows: this.#itemRows,
      modelProvider: this.session?.modelProvider,
      partialHistory: !!this.#turnsBackwardsCursor || this.#firstOwnTurn !== undefined,
      indexItem: (turn, index, entry) => {
        const item = turn.items[index];
        if (item.type === "userMessage" && item.clientId) {
          if (this.#echoes.length) published.add(item.clientId);
          if (this.latestDelivery?.clientId === item.clientId) {
            boundDelivery = { itemId: item.id, turn };
          }
        }
        let items = this.#deltaTargets.get(turn.id);
        if (!items) this.#deltaTargets.set(turn.id, (items = new Map()));
        items.set(item.id, { items: turn.items, index, seq: entry.seq });
        this.#deltas.ensure(entry.seq);
        if (entry.kind === "reasoning" && entry.running && !entry.values?.length) {
          this.#visibleRunningReasoning.ensure(entry.seq);
        }
        if (this.#id) {
          const isCommand = item.type === "commandExecution";
          const isFileChange = item.type === "fileChange";
          if (isCommand || isFileChange) {
            const key = previewId(this.#id, turn.id, item.id);
            if (isCommand || entry.retainedFileChange) this.#editReceipts.ensure(key);
            this.#pendingApprovalCounts.ensure(key);
            this.#liveApprovals.ensure(key);
          }
        }
      },
    });
    this.#deltas.clear();
    this.#visibleRunningReasoning.clear();
    this.#resolvedEntries.clear();
    if (published.size)
      this.#echoes = this.#echoes.filter((e) => !e.itemId || !published.has(e.itemId));
    if (boundDelivery && this.latestDelivery) {
      const current = this.latestDelivery;
      const nextState = current.state === "sending" ? "sent" : current.state;
      if (
        current.itemId !== boundDelivery.itemId ||
        current.turnId !== boundDelivery.turn.id ||
        current.state !== nextState
      ) {
        this.latestDelivery = {
          ...current,
          itemId: boundDelivery.itemId,
          turnId: boundDelivery.turn.id,
          state: nextState,
        };
      }
      this.#reconcileTerminalDelivery(boundDelivery.turn);
    }
    this.main = main;
    this.#syncLatestCompletedTurn();
  }

  #syncLatestCompletedTurn(): void {
    const turn = this.#turns.at(-1);
    this.latestCompletedTurnId = turn?.status === "completed" ? turn.id : undefined;
  }

  showFrom(threadId: string, turnId: string): void {
    if (threadId !== this.#id || this.#firstOwnTurn === turnId) return;
    this.#firstOwnTurn = turnId;
    this.#hiddenEntries = 0;
    this.#rebuildMain();
  }

  #upsertHook(started: boolean, turnId: string | null, run: HookRunSummary): void {
    let matched = false;
    if (!started) {
      for (let i = this.#hooks.length - 1; i >= 0; i--) {
        const candidate = this.#hooks[i];
        if (
          candidate.id === run.id &&
          candidate.run.status === "running" &&
          (!turnId || !candidate.turnId || candidate.turnId === turnId)
        ) {
          candidate.run = run;
          if (turnId) candidate.turnId = turnId;
          matched = true;
          break;
        }
      }
    }
    if (!matched) {
      const turn = turnId ? this.#turns.find((t) => t.id === turnId) : undefined;
      const items = turn?.items ?? [];
      let anchor = items.length - 1;
      while (
        anchor >= 0 &&
        (items[anchor].type === "hookRun" || items[anchor].type === "hookPrompt")
      ) {
        anchor--;
      }
      this.#hooks.push({
        key: `${run.id}:${++this.#hookSeq}`,
        id: run.id,
        turnId,
        afterItemId: items.at(-1)?.id,
        afterNonHookId: items[anchor]?.id,
        afterItemCount: items.length,
        run,
      });
    }
    this.#hooks = trimHooks(this.#hooks);
    if (this.#machine && this.#id) {
      this.#rememberHooks(`${this.#machine.id}:${this.#id}`, this.#hooks);
    }
  }

  #rememberHooks(cacheKey: string, hooks: HookRecord[]): void {
    this.#hooksByThread.delete(cacheKey);
    if (!hooks.length) return;
    this.#hooksByThread.set(cacheKey, { records: hooks, sequence: this.#hookSeq });
    while (this.#hooksByThread.size > maxCachedHookThreads) {
      const oldest = this.#hooksByThread.keys().next().value;
      if (oldest === undefined) break;
      this.#hooksByThread.delete(oldest);
    }
  }

  #upsertTurn(turn: Turn): void {
    const index = this.#turns.findIndex((t) => t.id === turn.id);
    if (index >= 0) {
      const existing = this.#turns[index];
      let items: ThreadItem[];
      if (turn.itemsView === "full" && turn.items.length) {
        items = [...turn.items];
      } else if (turn.items.length) {
        items = [...existing.items];
        for (const item of turn.items) {
          const itemIdx = items.findIndex((e) => e.id === item.id);
          if (itemIdx >= 0) items[itemIdx] = item;
          else items.push(item);
        }
      } else {
        items = existing.items;
      }
      this.#turns[index] = {
        ...turn,
        items,
        itemsView: existing.itemsView === "full" ? "full" : turn.itemsView,
      };
    } else {
      this.#turns.push({ ...turn, items: [...turn.items] });
    }
    this.#syncLatestCompletedTurn();
  }

  #upsertItem(turnId: string, item: ThreadItem): void {
    let turn = this.#turns.find((t) => t.id === turnId);
    if (!turn) {
      const created: Turn = {
        id: turnId,
        rootTurnId: null,
        items: [],
        itemsView: "full",
        status: "inProgress",
        error: null,
        startedAt: null,
        completedAt: null,
        durationMs: null,
      };
      this.#turns.push(created);
      turn = created;
      this.#syncLatestCompletedTurn();
    }
    if (item.type === "contextResetOutcome") {
      turn.items = turn.items.filter((existing) => {
        if (existing.type !== "contextCompaction" || !this.#liveItemIds.has(existing.id))
          return true;
        this.#liveItemIds.delete(existing.id);
        return false;
      });
    }
    const index = turn.items.findIndex((existing) => existing.id === item.id);
    if (index >= 0) turn.items[index] = item;
    else turn.items.push(item);
  }

  #appendItemDelta(turnId: string, itemId: string, update: (item: ThreadItem) => ThreadItem): void {
    const target = this.#deltaTargets.get(turnId)?.get(itemId);
    if (!target) return;
    const { items, index, seq } = target;
    const previous = items[index];
    const item = update(previous);
    if (item === previous) return;
    items[index] = item;
    const entry = itemToEntry(
      item,
      seq,
      0,
      turnId,
      "/root",
      this.#liveItemIds.has(itemId),
      this.#id,
      this.session?.modelProvider,
    );
    if (entry) {
      this.#deltas.set(seq, entry);
      if (
        entry.kind === "reasoning" &&
        entry.values?.length &&
        !this.#visibleRunningReasoning.peek(seq)
      ) {
        this.#visibleRunningReasoning.set(seq, true);
      }
    }
  }

  async close(): Promise<void> {
    const prevId = this.#id;
    const prevMachine = this.#machine;
    const resumeRequest = this.#resumeRequest;
    const predecessor = this.#predecessor;
    const maySubscribe = this.#maySubscribe;
    this.#id = undefined;
    this.#machine = undefined;
    this.retryNotice = undefined;
    this.latestDelivery = undefined;
    this.#liveItemIds.clear();
    this.live = [];
    this.#hooks = [];
    this.#stopNotifications?.();
    this.#stopNotifications = undefined;
    this.#stopApprovalRequests?.();
    this.#stopApprovalRequests = undefined;
    this.#clearPendingApprovals();
    this.#pendingApprovalCounts.reset();
    this.#liveApprovals.reset();
    this.#deltas.reset();
    this.#visibleRunningReasoning.reset();
    this.#editReceipts.reset();
    this.#captures = new EditReceipts();
    this.#resolvedEntries.clear();
    this.#stopOpen?.();
    this.#stopOpen = undefined;
    this.#requests.abort();
    this.#changesRefreshToken = undefined;
    this.#changesRefreshDirty = false;
    this.#processReads.clear();
    this.processes = [];
    if (predecessor) await predecessor;
    if (resumeRequest) await resumeRequest.catch(() => {});
    if (maySubscribe && prevId && prevMachine?.connection === "open") {
      await prevMachine.request("thread/unsubscribe", { threadId: prevId }).catch(() => {});
    }
  }

  #observeRoles(): void {
    const seen = this.roles;
    const added = this.roster.agents
      .map((agent) => agent.role)
      .filter((role, i, all): role is string => !!role && all.indexOf(role) === i)
      .filter((role) => !seen.includes(role));
    if (added.length) this.roles = [...seen, ...added];
  }

  roleColor(role: string | undefined): string | undefined {
    const index = role ? this.roles.indexOf(role) : -1;
    return index < 0 ? undefined : roleColor(index);
  }

  label(name: string | undefined): string {
    if (!name || name === "/root") return "main";
    return (this.identities.get(name)?.label ?? name).replace(/^\/root\//, "");
  }

  agent(name: string | undefined): Agent | undefined {
    return name ? this.byName.get(this.address(name)) : undefined;
  }

  address(name: string): string {
    return this.identities.get(name)?.name ?? name;
  }

  async readEditDetails(itemId: string | readonly string[], signal: AbortSignal, path?: string) {
    const machine = this.#machine;
    const id = this.#id;
    if (!machine || !id) throw new Error("Open a thread on an execution machine first.");
    const lifetime = AbortSignal.any([signal, this.#requests.signal]);
    const itemIds = typeof itemId === "string" ? [itemId] : itemId;
    const files: ReviewFile[] = [];
    let workspace = "";
    for (const targetItemId of itemIds) {
      let cursor: string | undefined;
      do {
        // Select one operation, optionally just one shell effect. Use the review page's
        // display limit so an oversized patch does not need reassembly here.
        const page = await machine.request<ThreadChangesReadResponse>(
          "thread/changes/read",
          {
            threadId: id,
            itemId: targetItemId,
            paths: path ? [path] : undefined,
            ...allChangeScopes,
            limit: changesPageSize,
            cursor,
          },
          { signal: lifetime },
        );
        lifetime.throwIfAborted();
        workspace = page.workspace ?? "";
        files.push(...page.files.map(changeFileReview));
        cursor = page.nextCursor ?? undefined;
      } while (cursor);
    }
    return { workspace, files };
  }

  async readContent(ref: ContentReference, signal?: AbortSignal): Promise<ContentResourceResponse> {
    const machine = this.#machine;
    const id = this.#id;
    if (!machine || !id) throw new Error("Open a thread on an execution machine first.");
    const lifetime = signal
      ? AbortSignal.any([signal, this.#requests.signal])
      : this.#requests.signal;
    return machine.resource<ContentResourceResponse>(
      "content",
      {
        thread: id,
        body: { thread: id, turnId: ref.turnId, itemId: ref.itemId, runPreview: ref.runPreview },
      },
      { signal: lifetime },
    );
  }

  async markdownImage(
    path: string,
    itemId: string | undefined,
    signal: AbortSignal,
  ): Promise<Blob> {
    const machine = this.#machine;
    const thread = this.#id;
    if (!machine || !thread) throw new Error("The image's machine is disconnected.");
    return machine.resource<Blob>(
      "attachment-image",
      { thread, body: { path, itemId, markdown: true } },
      { signal: AbortSignal.any([signal, this.#requests.signal]) },
    );
  }

  async image(
    entry: Pick<Entry, "itemId">,
    index: number,
    image: string,
    signal: AbortSignal,
  ): Promise<Blob> {
    const machine = this.#machine;
    const id = this.#id;
    if (!machine || !id) throw new Error("The image's machine is disconnected.");
    // http_resources.rs matches body.image against SHA-256 hex digest or "".
    // When itemId is present, omit raw file paths/URLs so lookup matches by itemId + index.
    const identity = /^[0-9a-f]{64}$/i.test(image) ? image : "";
    return machine.resource<Blob>(
      "image",
      { thread: id, body: { itemId: entry.itemId, index, image: identity } },
      { signal: AbortSignal.any([signal, this.#requests.signal]) },
    );
  }
}

const maxWatchedThreads = 6;
const warmIdleMs = 5 * 60_000;

type WatchedThread = {
  stream: Stream;
  dispose: () => void;
  timer?: ReturnType<typeof setTimeout>;
};

export class ThreadStreams {
  #hooks: HookCache = new Map();
  current = $state.raw(new Stream(this.#hooks));
  #selected?: WatchedThread;
  #watched = new Set<WatchedThread>();
  #retiring = new WeakMap<Machine, Map<string, Promise<void>>>();

  connect(
    id: string,
    machine: Machine,
    started?: InitialInput["started"],
    firstOwnTurn?: string,
  ): void {
    const previous = this.current;
    const selected = this.#selected?.stream;
    if (selected === previous && previous.threadId === id && previous.machine === machine) return;
    if (selected) this.release(selected.threadId, selected.machine);
    let next = [...this.#watched].find(
      ({ stream }) => stream.threadId === id && stream.machine === machine,
    );
    if (next) {
      clearTimeout(next.timer);
      next.timer = undefined;
      this.#watched.delete(next);
      next.stream.setSelected(true);
      if (firstOwnTurn) next.stream.showFrom(id, firstOwnTurn);
    } else {
      // A watched stream outlives the ThreadView effect that first selected it.
      // Keep its derived rows and roster reactive until eviction.
      let stream!: Stream;
      const dispose = $effect.root(() => {
        stream = new Stream(this.#hooks);
      });
      next = { stream, dispose };
      const predecessor = this.#retiring.get(machine)?.get(id);
      stream.connect(id, machine, { started, firstOwnTurn, familySource: previous, predecessor });
    }
    this.#selected = next;
    this.current = next.stream;
    this.#watched.add(next);
    if (this.#watched.size > maxWatchedThreads) {
      const oldest = this.#watched.values().next().value;
      if (oldest) this.#evict(oldest);
    }
  }

  release(id: string | undefined, machine: Machine | undefined): void {
    const watch = this.#selected;
    if (!watch || watch.stream.threadId !== id || watch.stream.machine !== machine) return;
    this.#selected = undefined;
    watch.stream.setSelected(false);
    watch.timer = setTimeout(() => this.#evict(watch), warmIdleMs);
  }

  #evict(watch: WatchedThread): void {
    clearTimeout(watch.timer);
    this.#watched.delete(watch);
    watch.dispose();
    const thread = watch.stream;
    const { threadId: id, machine } = thread;
    if (!id || !machine) return;
    if (this.current === thread) this.current = new Stream(this.#hooks);
    let retiring = this.#retiring.get(machine);
    if (!retiring) this.#retiring.set(machine, (retiring = new Map()));
    const done = thread.close();
    machine.retireThreadPrompts(id, done);
    retiring.set(id, done);
    void done.then(() => {
      if (retiring.get(id) === done) retiring.delete(id);
    });
  }
}

export const streams = new ThreadStreams();

const resumeCloseWaitMs = 1500;

function isThreadClosingForResume(err: unknown): boolean {
  return (
    err instanceof TransportError &&
    err.kind === "refused" &&
    /\bis closing;\s*retry thread\/resume\b/i.test(err.message)
  );
}

function waitForThreadClosed(machine: Machine, id: string, signal: AbortSignal): Promise<void> {
  if (signal.aborted) return Promise.resolve();
  return new Promise((resolve) => {
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      stop();
      signal.removeEventListener("abort", finish);
      resolve();
    };
    const stop = machine.onNotification((n) => {
      if (n.method === "thread/closed" && n.params.threadId === id) finish();
    });
    const timer = setTimeout(finish, resumeCloseWaitMs);
    signal.addEventListener("abort", finish, { once: true });
  });
}

function raceAbort<T>(promise: Promise<T>, signal?: AbortSignal): Promise<T> {
  if (!signal) return promise;
  if (signal.aborted) return Promise.reject(new TransportError("Canceled.", "canceled"));
  return new Promise<T>((resolve, reject) => {
    const onAbort = () => reject(new TransportError("Canceled.", "canceled"));
    signal.addEventListener("abort", onAbort, { once: true });
    promise.then(resolve, reject).finally(() => signal.removeEventListener("abort", onAbort));
  });
}
