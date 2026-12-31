import { GEMINI_WEB, type Session } from "./protocol";
import { restoreInput } from "./restored-input";
import type { HooksListResponse } from "@codex-protocol/v2/HooksListResponse";
import type { HooksTrustParams } from "@codex-protocol/v2/HooksTrustParams";
import type { Machine } from "./hub.svelte";
import { workspacePath } from "./diff";
import { canProvideSecret, errorText, TransportError, type Connection } from "./transport";
import { basename } from "./format";
import { streams } from "./stream.svelte";
import { SideAnswer } from "./side-answer.svelte";
import { questionOptions, questionReplyText, type QuestionReply } from "./questions";
import { PERSISTENT_EFFORT, persistentModels, resolveEffortAfterPersistent } from "./persistent";
import {
  attachmentOffsets,
  formatPathMention,
  prepareAttachments,
  selectionAppendix,
  skillOffset,
  textUploadSnapshot,
  uploadBytes,
  uploadLimit,
  type PendingAttachment,
} from "./attachments";
import type {
  Approval,
  ApprovalChoice,
  Attachment,
  CommandExecutionRequestApprovalResponse,
  Entry,
  FileChangeRequestApprovalResponse,
  McpServerElicitationRequestResponse,
  Model,
  ModelListResponse,
  Prompts,
  Question,
  QuestionCall,
  QueuedSubmission,
  ReasoningEffort,
  ServerNotification,
  ServerRequest,
  ShellGuardRequestApprovalResponse,
  ThreadAwayModeResponse,
  ThreadAwayModeState,
  ThreadForkResponse,
  ThreadPredictionRequestResponse,
  ThreadQueueAddParams,
  ThreadQueueListResponse,
  ThreadRevertResponse,
  ThreadSetNameParams,
  ThreadSettingsUpdateParams,
  ToolRequestUserInputResponse,
  TurnInterruptParams,
  TurnStartParams,
  TurnStartResponse,
  TurnSteerParams,
  UserInput,
} from "./protocol";

const encoder = new TextEncoder();

type Editor = {
  text: string;
  items: PendingAttachment[];
  skills: SelectedSkill[];
  restored?: ReturnType<typeof restoreInput>["restored"];
};

export type SelectedSkill = { start: number; name: string; path: string };

export const SLASH_COMMANDS = [
  { name: "/persistent", description: "Enable persistent mode" },
  { name: "/away", description: "Toggle waiting indefinitely at approvals and questions" },
  { name: "/context", description: "Show context-window usage breakdown" },
  { name: "/compact", description: "Compact context now; Tab queues while busy" },
  {
    name: "/autocompact",
    description: "Set session context token limit (e.g. 200k, 1m, default)",
    argument: "TOKENS",
  },
  { name: "/ps", description: "Show active processes" },
  { name: "/btw", description: "Ask a side question", argument: "QUESTION" },
  { name: "/oneoff", description: "Run a task in a separate conversation", argument: "TASK" },
  { name: "/rewind", description: "Rewind before a user message" },
  { name: "/archive", description: "Archive this thread" },
] as const;

export function parseAutoCompactTokens(
  raw: string,
): { ok: true; tokens: number | null } | { ok: false; error: string } {
  const usage = "Usage: /autocompact <tokens|default> (e.g. 200k, 500000, 1m)";
  const trimmed = raw.trim();
  if (!trimmed) return { ok: false, error: usage };
  let lower = trimmed.toLowerCase();
  if (lower === "default" || lower === "reset") return { ok: true, tokens: null };
  let scale = 1;
  if (lower.endsWith("k")) {
    scale = 1_000;
    lower = lower.slice(0, -1);
  } else if (lower.endsWith("m")) {
    scale = 1_000_000;
    lower = lower.slice(0, -1);
  }
  const cleaned = lower.replace(/[,_]/g, "");
  if (!cleaned || !/^(?:\d+(?:\.\d+)?|\.\d+)$/.test(cleaned)) {
    return { ok: false, error: usage };
  }
  const [wholePart = "", fracPart = ""] = cleaned.split(".");
  let total = wholePart ? Number.parseInt(wholePart, 10) * scale : 0;
  if (!Number.isSafeInteger(total)) return { ok: false, error: usage };
  if (fracPart) {
    let fracScale = scale;
    for (const ch of fracPart) {
      if (fracScale % 10 !== 0) return { ok: false, error: usage };
      fracScale /= 10;
      total += (ch.charCodeAt(0) - 48) * fracScale;
      if (!Number.isSafeInteger(total)) return { ok: false, error: usage };
    }
  }
  if (total <= 0) return { ok: false, error: usage };
  return { ok: true, tokens: total };
}

export function supportsCommand(
  name: string,
  session?: Pick<Session, "capabilities" | "modelProvider">,
) {
  const capabilities = session?.capabilities;
  // A fresh draft has no thread capabilities until admission.
  const gemini = session?.modelProvider === GEMINI_WEB;
  switch (name) {
    case "/persistent":
      return !gemini;
    case "/btw":
    case "/oneoff":
      return capabilities?.sideThread ?? !gemini;
    case "/rewind":
      return capabilities?.revert ?? !gemini;
    case "/compact":
      return capabilities?.reset !== false;
    default:
      return true;
  }
}

type DraftAttachments = {
  count: number;
  read: () => Promise<Attachment[]>;
};

type SlashActions = {
  archive: () => void;
  rewind: () => string | undefined;
  openContext?: () => void;
  pickPersistentModel?: (models: Model[]) => void;
  oneOff: (
    task: string,
    readAttachments: DraftAttachments["read"],
    skills?: SelectedSkill[],
  ) => Promise<string | undefined>;
};

export type RewindPreview = { changeIds: string[]; reason: string | null };

export type RecoveryDraft = {
  id: string;
  expectedPreviousTurnId?: string;
  clientUserMessageId?: string;
  input: UserInput[];
  shell?: string;
  queued: boolean;
  error?: string;
  responsesapiClientMetadata?: QueuedSubmission["responsesapiClientMetadata"];
};

// Keep an explicit skill selection only while its original token survives
// the edit. Manually typed skill names use the native resolver instead.
export function skillsAfterEdit(
  before: string,
  after: string,
  skills: SelectedSkill[],
): SelectedSkill[] {
  if (before === after || !skills.length) return skills;
  let start = 0;
  while (start < before.length && before[start] === after[start]) start++;
  let oldEnd = before.length;
  let newEnd = after.length;
  while (oldEnd > start && newEnd > start && before[oldEnd - 1] === after[newEnd - 1]) {
    oldEnd--;
    newEnd--;
  }
  return skills.flatMap((skill) => {
    const end = skill.start + skill.name.length + 1;
    if (end > start && skill.start < oldEnd) return [];
    const offset = end <= start ? skill.start : skill.start + newEnd - oldEnd;
    return skillOffset(after, "$" + skill.name, offset) === offset
      ? [{ ...skill, start: offset }]
      : [];
  });
}

type QuestionDraft = {
  choice: number | "skip" | undefined;
  text: string;
  note: string;
  items: PendingAttachment[];
  sending: boolean;
  accepted: boolean;
};

export type QuestionAnswer = {
  question: string;
  choice?: number;
  text?: string;
  note?: string;
  skip?: boolean;
  items?: PendingAttachment[];
};

type PromptState = {
  drafts: Record<string, QuestionDraft>;
  deny?: number;
  reason: string;
  sending: boolean;
  accepted: boolean;
  error?: string;
  resolved?: boolean;
};

type PromptLifetime = { viewId: string; draft?: PromptState };

export function questionDraft(question: Question): QuestionDraft {
  const recommended = question.options?.findIndex((option) => option.recommended) ?? -1;
  return {
    choice: recommended >= 0 ? recommended : question.options?.length ? undefined : 0,
    text: "",
    note: "",
    items: [],
    sending: false,
    accepted: false,
  };
}

export function questionAnswers(
  call: QuestionCall,
  drafts: Record<string, QuestionDraft>,
  id?: string,
): QuestionAnswer[] {
  const questions = call.blocking ? call.questions : call.questions.filter((q) => q.id === id);
  if (!questions.length) throw new Error("Choose a question to answer.");
  let bytes = 0;
  return questions.map((q) => {
    const draft = drafts[q.id];
    const written = draft?.choice === (q.options?.length ?? 0);
    const items =
      draft && draft.choice !== "skip" && (!call.blocking || written) ? draft.items : [];
    if (!draft || draft.choice === undefined || (written && !draft.text.trim() && !items.length)) {
      throw new Error(
        call.blocking
          ? "Answer every question or skip it."
          : "Choose an option, write an answer or skip this question.",
        { cause: q.id },
      );
    }
    bytes += uploadBytes(items);
    if (bytes > uploadLimit)
      throw new Error("Uploads exceed the 32 MiB limit. Remove images and try again.", {
        cause: q.id,
      });
    return {
      question: q.id,
      choice: typeof draft.choice === "number" && !written ? draft.choice + 1 : undefined,
      text: written ? draft.text : "",
      note: typeof draft.choice === "number" && !written ? draft.note : "",
      skip: draft.choice === "skip",
      ...(items.length ? { items } : {}),
    };
  });
}

function inferImageMime(name: string): string {
  const ext = name.split(".").pop()?.toLowerCase();
  switch (ext) {
    case "png":
      return "image/png";
    case "jpg":
    case "jpeg":
      return "image/jpeg";
    case "gif":
      return "image/gif";
    case "webp":
      return "image/webp";
    case "svg":
      return "image/svg+xml";
    case "bmp":
      return "image/bmp";
    case "avif":
      return "image/avif";
    default:
      return "application/octet-stream";
  }
}

function newClientMessageId(): string {
  return (
    globalThis.crypto?.randomUUID?.() ??
    `msg-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`
  );
}

function formatShellArg(arg: string): string {
  if (arg === "") return "''";
  if (/^[A-Za-z0-9_./:@%+=,-]+$/.test(arg)) return arg;
  for (let i = 0; i < arg.length; i++) {
    const code = arg.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) return JSON.stringify(arg);
  }
  return `'${arg.replaceAll("'", "'\\''")}'`;
}

export function toNativeUserInput(
  text: string,
  attachments: Attachment[] = [],
  skills: SelectedSkill[] = [],
  retainedLabels: string[] = [],
): UserInput[] {
  const items: UserInput[] = [];
  const selections: string[] = [];
  if (text.trim()) {
    const elements = attachments.flatMap((attachment) => {
      const placeholder =
        attachment.placeholder ??
        (attachment.source === "selection" && attachment.inline
          ? `[Selected ${attachment.name}]`
          : undefined);
      if (!placeholder) return [];
      const [offset] = attachmentOffsets(text, placeholder);
      if (offset === undefined) return [];
      const start = encoder.encode(text.slice(0, offset)).length;
      const end = start + encoder.encode(placeholder).length;
      return [{ byteRange: { start, end }, placeholder }];
    });
    for (const placeholder of retainedLabels) {
      const [at, duplicate] = attachmentOffsets(text, placeholder);
      if (at === undefined || duplicate !== undefined) continue;
      const start = encoder.encode(text.slice(0, at)).length;
      elements.push({
        placeholder,
        byteRange: { start, end: start + encoder.encode(placeholder).length },
      });
    }
    // ES2022 has no toSorted; elements is owned by this projection.
    // oxlint-disable-next-line unicorn/no-array-sort
    elements.sort((a, b) => a.byteRange.start - b.byteRange.start);
    items.push({ type: "text", text, text_elements: elements });
  }
  for (const att of attachments) {
    if (att.source === "retained") items.push(att.input);
    else if (att.source === "path") {
      if (att.fileReference) {
        const mention = formatPathMention(att.path);
        if (att.placeholder !== mention || !attachmentOffsets(text, mention).length) {
          items.push({ type: "text", text: mention, text_elements: [] });
        }
      } else {
        items.push({ type: "localImage", path: att.path });
      }
    } else if (att.source === "upload") {
      const url = att.data.startsWith("data:")
        ? att.data
        : `data:${att.mime || inferImageMime(att.name)};base64,${att.data}`;
      items.push({ type: "image", url });
    } else if (att.source === "selection") {
      const label = att.placeholder ?? `[Selected ${att.name}]`;
      if (!text.includes(label)) continue;
      let fenceLength = 3;
      for (const [run] of att.data.matchAll(/`+/g))
        fenceLength = Math.max(fenceLength, run.length + 1);
      const fence = "`".repeat(fenceLength);
      const origin = att.path ? ` (${att.path})` : "";
      selections.push(
        `- ${label.slice(10, -1)}${origin}:\n  ${fence}\n  ${att.data.replaceAll("\n", "\n  ")}\n  ${fence}`,
      );
    }
  }
  if (selections.length) {
    items.push({
      type: "text",
      text: selectionAppendix + selections.join("\n"),
      text_elements: [],
    });
  }
  if (attachments.some((item) => item.source === "textUpload")) {
    const snapshot = textUploadSnapshot(attachments, newClientMessageId());
    if (snapshot) items.push({ type: "text", text: snapshot, text_elements: [] });
  }
  for (const { name, path } of skills) items.push({ type: "skill", name, path });
  return items;
}

function approvalChoices(remember: boolean, denyWithReason = false): ApprovalChoice[] {
  const choices: ApprovalChoice[] = [{ id: 0, label: "Allow once", decision: "accept" }];
  if (remember) choices.push({ id: 1, label: "Allow for session", decision: "acceptForSession" });
  choices.push({
    id: choices.length,
    label: denyWithReason ? "Deny" : "Decline",
    decision: "decline",
    deny: denyWithReason,
  });
  return choices;
}

const KNOWN_SERVER_REQUEST_METHODS = new Set<string>([
  "item/commandExecution/requestApproval",
  "item/fileChange/requestApproval",
  "mcpServer/elicitation/request",
  // Local terminal handles permission prompts; remote web clients
  // must ignore them rather than replying with an error that denies them.
  "item/permissions/requestApproval",
  "shellGuard/requestApproval",
  "item/tool/requestUserInput",
  "shellGuard/requestSecret",
]);

export function serverRequestToPrompt(
  req: ServerRequest,
  threadId: string,
  endpoint?: string,
): { kind: "approval"; approval: Approval } | { kind: "question"; call: QuestionCall } | undefined {
  switch (req.method) {
    case "mcpServer/elicitation/request": {
      const { threadId: owner, serverName, mode, _meta: meta, message } = req.params;
      // Only the native empty tool approval form can be answered with a decision.
      if (
        owner !== threadId ||
        mode !== "form" ||
        !meta ||
        typeof meta !== "object" ||
        Array.isArray(meta) ||
        meta.codex_approval_kind !== "mcp_tool_call" ||
        typeof meta.tool_name !== "string" ||
        !meta.tool_name.trim() ||
        req.params.requestedSchema?.type !== "object" ||
        !req.params.requestedSchema.properties ||
        Object.keys(req.params.requestedSchema.properties).length !== 0 ||
        req.params.requestedSchema.required?.length
      )
        return undefined;
      const persist = meta.persist;
      return {
        kind: "approval",
        approval: {
          id: String(req.id),
          requestId: req.id,
          method: req.method,
          threadId,
          title: `Approve MCP tool: ${serverName}:${meta.tool_name}`,
          subject: JSON.stringify(meta.tool_params, null, 2),
          details: [message],
          choices: approvalChoices(
            persist === "session" || (Array.isArray(persist) && persist.includes("session")),
          ),
        },
      };
    }
    case "item/commandExecution/requestApproval": {
      if (req.params.threadId !== threadId) return undefined;
      const details: string[] = [];
      if (req.params.cwd) details.push(`Directory: ${req.params.cwd}`);
      if (req.params.networkApprovalContext)
        details.push(`Network host: ${req.params.networkApprovalContext.host}`);
      if (req.params.reason) details.push(req.params.reason);
      return {
        kind: "approval",
        approval: {
          id: String(req.id),
          requestId: req.id,
          method: req.method,
          threadId,
          title: "Approve command execution",
          subject: req.params.command ?? undefined,
          details,
          choices: approvalChoices(
            req.params.kind === "command" &&
              req.params.networkApprovalContext == null &&
              req.params.additionalPermissions == null &&
              req.params.availableDecisions?.includes("acceptForSession") === true,
          ),
        },
      };
    }
    case "item/fileChange/requestApproval": {
      if (req.params.threadId !== threadId) return undefined;
      const details: string[] = [];
      if (req.params.reason) details.push(req.params.reason);
      return {
        kind: "approval",
        approval: {
          id: String(req.id),
          requestId: req.id,
          method: req.method,
          threadId,
          title: "Approve file change",
          subject: req.params.grantRoot ?? undefined,
          details,
          choices: approvalChoices(req.params.reason == null && req.params.grantRoot == null),
        },
      };
    }
    case "shellGuard/requestSecret":
    case "shellGuard/requestApproval": {
      if (req.params.threadId !== threadId) return undefined;
      const { executable, argv, cwd } = req.params;
      const args =
        argv[0] === executable || argv[0] === basename(executable) ? argv.slice(1) : argv;
      const shell = {
        id: String(req.id),
        requestId: req.id,
        threadId,
        subject: [executable, ...args].map(formatShellArg).join(" "),
        details: cwd ? [`Directory: ${cwd}`] : [],
      };
      if (req.method === "shellGuard/requestSecret") {
        return {
          kind: "approval",
          approval: {
            ...shell,
            method: req.method,
            request: req,
            title: req.params.kind === "sudoPassword" ? "Sudo password" : "GPG passphrase",
            canProvide: !!endpoint && canProvideSecret(endpoint),
            choices: [],
          },
        };
      }
      return {
        kind: "approval",
        approval: {
          ...shell,
          method: req.method,
          title: "Approve guarded shell action",
          choices: approvalChoices(req.params.kind === "remoteWrite", true),
        },
      };
    }
    case "item/tool/requestUserInput": {
      if (req.params.threadId !== threadId) return undefined;
      const hasSecret = req.params.questions.some((q) => q.isSecret);
      return {
        kind: "question",
        call: {
          id: String(req.id),
          requestId: req.id,
          threadId,
          blocking: req.params.isBlocking,
          secretBlocked: hasSecret,
          questions: req.params.questions.map((q) => ({
            id: q.id,
            header: q.header ?? undefined,
            question: q.question,
            isSecret: q.isSecret,
            options: questionOptions(q.options),
          })),
        },
      };
    }
    default:
      return undefined;
  }
}

const predictionsStorageKey = "mekugi.predictions";

function readPredictionsEnabled(): boolean {
  try {
    return localStorage.getItem(predictionsStorageKey) !== "false";
  } catch {
    return true;
  }
}

export class ThreadControl {
  // A warm stream can be open before controls attach to its machine.
  #id = $state<string>();
  #main?: string;
  #machine = $state.raw<Machine>();
  #stopRequests?: () => void;
  #stopNotifications?: () => void;
  #stopOpen?: () => void;
  #queueRead = 0;
  #awayState = $state.raw<ThreadAwayModeState>();
  #editors = new WeakMap<Machine, Map<string, Editor>>();
  #editorRevision = $state(0);
  taking = $state.raw<Editor>();
  #nextPromptView = 0;
  #promptLifetimes = new WeakMap<ServerRequest, PromptLifetime>();
  #visiblePrompts = new Map<string, PromptLifetime>();
  #asyncPromptDrafts = new Map<string, PromptState>();
  #recoveryByMachine = new WeakMap<Machine, Map<string, RecoveryDraft[]>>();
  #answersByMachine = new WeakMap<Machine, Map<string, SideAnswer>>();
  #effortBeforePersistent = new WeakMap<Machine, Map<string, ReasoningEffort>>();
  #predictionRequest?: {
    threadId: string;
    sourceTurnId: string;
    controller: AbortController;
  };
  #predictionTimer?: ReturnType<typeof setTimeout>;

  #hookReview?: AbortController;
  #hookReviewPending = $state(false);
  hookReviewError = $state<string>();

  get awaitingHookReview(): boolean {
    return this.#hookReviewPending || this.prompts.approvals[0]?.method === "hooks/trust";
  }

  pending = $state(0);
  error = $state<string | undefined>();
  prompts = $state.raw<Prompts>({ approvals: [], questions: [] });
  queued = $state.raw<QueuedSubmission[]>([]);
  recoveries = $state.raw<RecoveryDraft[]>([]);
  sideAnswer = $state.raw<SideAnswer>();
  predictionsEnabled = $state(readPredictionsEnabled());
  prediction = $state<string>();

  get connection(): Connection {
    return this.#machine?.connection ?? "connecting";
  }

  get threadId(): string | undefined {
    return this.#id;
  }

  get machine(): Machine | undefined {
    return this.#machine;
  }

  get away(): boolean {
    return this.#awayState?.enabled ?? false;
  }

  connect(id: string, machine: Machine, main = id): void {
    if (this.#id === id && this.#main === main && this.#machine === machine && this.#stopRequests)
      return;
    this.release();
    this.#id = id;
    this.#main = main;
    this.#machine = machine;
    this.sideAnswer = this.#answersByMachine.get(machine)?.get(main);
    this.recoveries = this.#recoveryByMachine.get(machine)?.get(id) ?? [];
    this.error = undefined;
    this.queued = [];
    this.#stopNotifications = machine.onNotification((n) => this.#onNotification(n));
    this.#listenForPrompts(machine);
    this.#stopOpen = machine.onOpen(() => {
      this.#listenForPrompts(machine);
      void this.#refreshQueue();
      void this.#refreshAwayMode();
    });
    void this.#refreshQueue();
    void this.#refreshAwayMode();
  }

  release(id?: string, machine?: Machine): void {
    if (id && this.#id !== id) return;
    if (machine && this.#machine !== machine) return;
    this.#stopRequests?.();
    this.#stopRequests = undefined;
    this.#stopNotifications?.();
    this.#stopNotifications = undefined;
    this.#stopOpen?.();
    this.#stopOpen = undefined;
    this.#id = undefined;
    this.#main = undefined;
    this.#machine = undefined;
    this.#awayState = undefined;
    this.#clearPrediction();
    this.sideAnswer = undefined;
    this.#clearPrompts();
    this.#asyncPromptDrafts.clear();
    this.queued = [];
    this.recoveries = [];
    ++this.#queueRead;
    this.error = undefined;
  }

  async reviewHooks(attached: boolean): Promise<void> {
    const machine = this.#machine;
    const threadId = this.#id;
    if (this.#hookReview || !threadId || threadId !== this.#main || machine?.connection !== "open")
      return;
    this.#hookReviewPending = attached;
    if (!attached) return;
    this.#hookReview = new AbortController();
    const { signal } = this.#hookReview;
    try {
      const inventory = await machine.request<HooksListResponse>(
        "hooks/list",
        { threadId },
        { signal },
      );
      if (signal.aborted || inventory.bypassHookTrust) return;
      const approvals: Approval[] = [];
      for (const entry of inventory.data) {
        for (const hook of entry.hooks) {
          if (hook.trustStatus !== "untrusted" && hook.trustStatus !== "modified") continue;
          if (!hook.key || !hook.currentHash) {
            this.hookReviewError = "The hook inventory omitted a trust identity.";
            continue;
          }
          const id = `hook-trust:${++this.#nextPromptView}`;
          const details = [
            `Trust: ${hook.trustStatus}`,
            `Source: ${workspacePath(hook.sourcePath, entry.cwd ?? "")}`,
            `Event: ${hook.eventName}`,
          ];
          if (hook.matcher) details.push(`Matcher: ${hook.matcher}`);
          if (!hook.enabled) details.push("Disabled; trusting does not enable this hook.");
          details.push("Hooks can execute commands. Trust only hooks you have reviewed.");
          this.#visiblePrompts.set(id, { viewId: id });
          approvals.push({
            id,
            threadId,
            method: "hooks/trust",
            key: hook.key,
            currentHash: hook.currentHash,
            title: "Trust this hook?",
            subject:
              hook.handlerType === "command"
                ? hook.command
                : hook.handlerType === "mcpTool"
                  ? `${hook.server} ${hook.tool}`
                  : hook.handlerType,
            details,
            choices: [
              { id: 0, label: "Continue without trusting", decision: "decline" },
              { id: 1, label: "Trust this hook", decision: "accept" },
            ],
          });
        }
      }
      this.prompts = { ...this.prompts, approvals: [...approvals, ...this.prompts.approvals] };
    } catch (error) {
      if (!signal.aborted) this.hookReviewError = `Could not check hook trust: ${errorText(error)}`;
    } finally {
      if (!signal.aborted) this.#hookReviewPending = false;
    }
  }

  editor(machine: Machine, thread: string): Editor {
    void this.#editorRevision;
    let editors = this.#editors.get(machine);
    if (!editors) this.#editors.set(machine, (editors = new Map()));
    let entry = editors.get(thread);
    if (!entry) {
      entry = { text: "", items: [], skills: [] };
      editors.set(thread, entry);
    }
    return entry;
  }

  #restore(machine: Machine, thread: string, draft: RecoveryDraft) {
    let editors = this.#editors.get(machine);
    if (!editors) this.#editors.set(machine, (editors = new Map()));
    editors.set(thread, restoreInput(draft));
    this.#editorRevision++;
  }

  prompt(id: string): PromptState {
    const lifetime = this.#visiblePrompts.get(id);
    if (lifetime?.draft) return lifetime.draft;
    const asyncDraft = this.#asyncPromptDrafts.get(id);
    if (asyncDraft) return asyncDraft;
    const draft = $state<PromptState>({
      drafts: {},
      reason: "",
      sending: false,
      accepted: false,
    });
    if (lifetime) lifetime.draft = draft;
    else if (id.startsWith("async:")) this.#asyncPromptDrafts.set(id, draft);
    return draft;
  }

  retainAsyncPromptDrafts(calls: readonly QuestionCall[]): void {
    const pending = new Set(calls.map((call) => call.id));
    for (const id of this.#asyncPromptDrafts.keys())
      if (!pending.has(id)) this.#asyncPromptDrafts.delete(id);
  }

  #clearPrompts(): void {
    this.#hookReview?.abort();
    this.#hookReview = undefined;
    this.#hookReviewPending = false;
    this.hookReviewError = undefined;
    this.prompts = { approvals: [], questions: [] };
    this.#visiblePrompts.clear();
  }

  #listenForPrompts(machine: Machine): void {
    this.#stopRequests?.();
    this.#clearPrompts();
    this.#hookReviewPending = this.#id === this.#main;
    this.#stopRequests = machine.onServerRequest((req) => this.#onServerRequest(req));
  }

  #removePrompt(id: string): void {
    this.#visiblePrompts.delete(id);
    this.prompts = {
      approvals: this.prompts.approvals.filter((a) => a.id !== id),
      questions: this.prompts.questions.filter((q) => q.id !== id),
    };
  }

  #onServerRequest(req: ServerRequest): void {
    if (!KNOWN_SERVER_REQUEST_METHODS.has(req.method)) {
      this.#machine?.respondError(
        req.id,
        -32601,
        `unsupported web client server request: ${req.method}`,
      );
      return;
    }
    if (!this.#id) return;
    const mapped = serverRequestToPrompt(req, this.#id, this.#machine?.endpoint);
    if (!mapped) {
      if (req.method === "mcpServer/elicitation/request" && req.params.threadId === this.#id)
        this.#machine?.respondError(req.id, -32601, "Unsupported MCP elicitation in WebUI");
      return;
    }
    // The channel replays the same request object while it remains pending. Weak
    // keys let drafts expire on resolution, eviction, or a replacement channel.
    let lifetime = this.#promptLifetimes.get(req);
    if (!lifetime) {
      lifetime = { viewId: String(++this.#nextPromptView) };
      this.#promptLifetimes.set(req, lifetime);
    }
    const id = lifetime.viewId;
    if (this.#visiblePrompts.has(id)) return;
    this.#visiblePrompts.set(id, lifetime);
    if (mapped.kind === "approval") {
      this.prompts = {
        ...this.prompts,
        approvals: [...this.prompts.approvals, { ...mapped.approval, id }],
      };
    } else {
      this.prompts = {
        ...this.prompts,
        questions: [...this.prompts.questions, { ...mapped.call, id }],
      };
    }
  }

  #onNotification(notification: ServerNotification): void {
    if (!this.#id) return;
    switch (notification.method) {
      case "thread/awayMode/changed":
        if (
          this.#main === notification.params.state.rootThreadId ||
          this.#awayState?.familyId === notification.params.state.familyId
        )
          this.#applyAwayMode(notification.params.state);
        break;
      case "turn/started":
      case "thread/reverted":
        if (notification.params.threadId === this.#id) this.#clearPrediction();
        break;
      case "turn/completed":
        if (
          notification.params.threadId === this.#id &&
          notification.params.turn.status === "completed"
        ) {
          this.#requestPrediction(notification.params.turn.id, "live");
        }
        break;
      case "serverRequest/resolved": {
        const { requestId, threadId } = notification.params;
        if (threadId !== this.#id) break;
        const prompt =
          this.prompts.approvals.find((a) => a.requestId === requestId) ??
          this.prompts.questions.find((q) => q.requestId === requestId);
        if (prompt) this.#removePrompt(prompt.id);
        break;
      }
      case "thread/closed":
      case "thread/archived":
      case "thread/deleted":
        if (notification.params.threadId === this.#id) {
          this.#clearPrompts();
          this.#clearPrediction();
        }
        break;
      case "thread/queue/changed":
        if (notification.params.threadId === this.#id) void this.#refreshQueue();
        break;
    }
  }

  #applyAwayMode(state: ThreadAwayModeState): void {
    if (this.#awayState?.familyId === state.familyId && this.#awayState.revision > state.revision)
      return;
    this.#awayState = state;
  }

  async #refreshAwayMode(): Promise<void> {
    const machine = this.#machine;
    const threadId = this.#id;
    if (!machine || !threadId || machine.connection !== "open") return;
    try {
      const { state } = await machine.request<ThreadAwayModeResponse>("thread/awayMode", {
        threadId,
        action: "read",
      });
      if (state && this.#machine === machine && this.#id === threadId) this.#applyAwayMode(state);
    } catch {
      // An unloaded session has no live Away state.
    }
  }

  setPredictions(enabled: boolean): void {
    if (this.predictionsEnabled === enabled) return;
    this.predictionsEnabled = enabled;
    try {
      localStorage.setItem(predictionsStorageKey, String(enabled));
    } catch {
      // Ignore unavailable storage.
    }
    if (enabled) this.#requestPrediction(streams.current.latestCompletedTurnId, "catch_up");
    else this.#clearPrediction();
  }

  requestCatchUpPrediction(turnId: string | undefined, delayMs = 250): void {
    this.#requestPrediction(turnId, "catch_up", delayMs);
  }

  #clearPrediction(): void {
    clearTimeout(this.#predictionTimer);
    this.#predictionTimer = undefined;
    this.#predictionRequest?.controller.abort();
    this.#predictionRequest = undefined;
    this.prediction = undefined;
  }

  #requestPrediction(
    turnId: string | undefined,
    trigger: "live" | "catch_up" = "live",
    delayMs = 0,
  ): void {
    const machine = this.#machine;
    const threadId = this.#id;
    if (
      !this.predictionsEnabled ||
      streams.current.session?.modelProvider === GEMINI_WEB ||
      !machine ||
      !threadId ||
      threadId !== this.#main ||
      !turnId ||
      this.#predictionRequest?.sourceTurnId === turnId
    )
      return;
    const stream = streams.current;
    if (
      stream.machine === machine &&
      stream.threadId === threadId &&
      stream.latestFollowUp?.turnId === turnId
    ) {
      this.#clearPrediction();
      return;
    }
    clearTimeout(this.#predictionTimer);
    this.#predictionTimer = undefined;
    if (delayMs > 0) {
      this.#predictionTimer = setTimeout(() => {
        this.#predictionTimer = undefined;
        if (this.#machine === machine && this.#id === threadId)
          this.#requestPrediction(turnId, trigger);
      }, delayMs);
      return;
    }
    this.#predictionRequest?.controller.abort();
    const controller = new AbortController();
    const request = { threadId, sourceTurnId: turnId, controller };
    this.#predictionRequest = request;
    this.prediction = undefined;
    void machine
      .request<ThreadPredictionRequestResponse>(
        "thread/prediction/request",
        { threadId, sourceTurnId: turnId, automatic: true, trigger },
        { signal: controller.signal },
      )
      .then(({ text }) => {
        if (request === this.#predictionRequest) this.prediction = text?.trim() || undefined;
      })
      .catch(() => {
        if (request === this.#predictionRequest) this.#clearPrediction();
      });
  }

  async #refreshQueue(): Promise<void> {
    if (!this.#id || !this.#machine || this.#machine.connection !== "open") return;
    const threadId = this.#id;
    const machine = this.#machine;
    const revision = ++this.#queueRead;
    try {
      // The native queue and list both have a maximum of 100 submissions.
      const response = await machine.request<ThreadQueueListResponse>("thread/queue/list", {
        threadId,
        limit: 100,
      });
      if (revision === this.#queueRead) this.queued = response.data ?? [];
    } catch {
      // Queue listing is optional.
    }
  }

  get followUp(): Entry | undefined {
    const stream = streams.current;
    if (
      stream.machine !== this.#machine ||
      stream.threadId !== this.#id ||
      this.connection !== "open" ||
      !stream.attached ||
      stream.hydrating ||
      stream.error ||
      stream.activeTurnId ||
      stream.status.running ||
      this.pending ||
      this.queued.length ||
      this.awaitingHookReview ||
      this.prompts.approvals.length ||
      this.prompts.questions.length ||
      stream.main.questions.length
    )
      return;
    return stream.latestFollowUp;
  }

  async sendInput(
    text: string,
    attachments: Attachment[] | DraftAttachments = [],
    options: {
      queue?: boolean;
      followUp?: Entry;
      restored?: Editor["restored"];
      signal?: AbortSignal;
      skills?: SelectedSkill[];
      slashActions?: SlashActions;
      onSubmit?: () => void;
      onRecovery?: () => void;
      onStarted?: (turnId: string) => void;
    } = {},
  ): Promise<string | undefined> {
    const id = this.#id;
    const machine = this.#machine;
    if (!id || !machine) return "Open a thread on an execution machine first.";
    if (this.awaitingHookReview) return "Review hook trust before sending input.";
    const stream = streams.current;
    const draftAttachments: DraftAttachments = Array.isArray(attachments)
      ? { count: attachments.length, read: () => Promise.resolve(attachments) }
      : attachments;
    let shell: string | undefined;
    let input: UserInput[] = [];
    if (options.followUp) {
      // A suggestion is literal user text, never a command or the editor draft.
      if (
        !options.followUp.turnId ||
        this.followUp !== options.followUp ||
        !options.followUp.followUps?.actions.some((a) => a.query === text)
      )
        return "This follow-up is no longer available.";
      input = toNativeUserInput(text);
    } else if (!options.onStarted && text.startsWith("!")) {
      shell = text.slice(1).trim();
      if (!shell) return "Enter a shell command after !.";
      if (draftAttachments.count) return "Shell commands do not accept attachments.";
    } else {
      if (!options.onStarted) {
        const slash = await this.#trySlashCommand(
          text,
          { id, machine },
          draftAttachments,
          !!options.queue,
          options.skills,
          options.signal,
          options.slashActions,
        );
        if (slash.handled) return slash.error;
      }
      input = toNativeUserInput(
        text,
        await draftAttachments.read(),
        options.skills,
        options.restored?.labels,
      );
      if (!input.length) return "Write a message or attach something.";
    }
    const draft: RecoveryDraft = {
      id: newClientMessageId(),
      clientUserMessageId: options.restored?.clientUserMessageId,
      responsesapiClientMetadata: options.restored?.responsesapiClientMetadata,
      input,
      shell,
      expectedPreviousTurnId: options.followUp?.turnId,
      queued: !options.followUp && !!options.queue,
    };
    const activeTurn = stream.activeTurnId;
    this.pending++;
    this.error = undefined;
    let handedOff = false;
    try {
      const turn = await this.#submitDraft(
        machine,
        id,
        draft,
        activeTurn,
        options.signal,
        options.onSubmit &&
          (() => {
            handedOff = true;
            options.onSubmit?.();
          }),
      );
      if (this.#machine === machine && this.#id === id) this.#clearPrediction();
      if (turn) options.onStarted?.(turn.id);
      return undefined;
    } catch (err) {
      const message = errorText(err, true);
      if (handedOff || !(err instanceof TransportError && err.kind === "canceled")) {
        this.#updateRecoveries(machine, id, (list) => [...list, { ...draft, error: message }]);
        options.onRecovery?.();
      }
      return message;
    } finally {
      this.pending = Math.max(0, this.pending - 1);
    }
  }

  async #submitDraft(
    machine: Machine,
    threadId: string,
    draft: RecoveryDraft,
    activeTurn?: string,
    signal?: AbortSignal,
    onSubmit?: () => void,
  ) {
    const stream =
      streams.current.machine === machine && streams.current.threadId === threadId
        ? streams.current
        : undefined;
    if (stream) await stream.ensureAttached(signal);
    if (draft.shell !== undefined) {
      await machine.request(
        draft.queued ? "thread/queue/shellCommand" : "thread/shellCommand",
        { threadId, command: draft.shell },
        { signal },
      );
    } else {
      const common = {
        threadId,
        input: draft.input,
        clientUserMessageId: draft.clientUserMessageId ?? draft.id,
        ...(draft.responsesapiClientMetadata
          ? { responsesapiClientMetadata: draft.responsesapiClientMetadata }
          : {}),
      };
      if (draft.queued) {
        const params: ThreadQueueAddParams = common;
        await machine.request("thread/queue/add", params, { signal });
      } else {
        const rollback = streams.current.echoMessage(
          machine,
          threadId,
          common.clientUserMessageId,
          draft.input,
        );
        try {
          onSubmit?.();
          // Retrying a follow-up must not steer work started on another client.
          if (activeTurn && !draft.expectedPreviousTurnId) {
            const params: TurnSteerParams = { ...common, expectedTurnId: activeTurn };
            await machine.request("turn/steer", params, { signal });
            streams.current.markSent(machine, threadId, common.clientUserMessageId, activeTurn);
          } else {
            const params: TurnStartParams = draft.expectedPreviousTurnId
              ? { ...common, expectedPreviousTurnId: draft.expectedPreviousTurnId }
              : common;
            try {
              const { turn } = await machine.request<TurnStartResponse>("turn/start", params, {
                signal,
              });
              streams.current.markSent(machine, threadId, common.clientUserMessageId, turn?.id);
              return turn;
            } catch (error) {
              if (!stream || !isThreadNotFound(error)) throw error;
              stream.markDetached();
              await stream.ensureAttached(signal);
              const { turn } = await machine.request<TurnStartResponse>("turn/start", params, {
                signal,
              });
              streams.current.markSent(machine, threadId, common.clientUserMessageId, turn?.id);
              return turn;
            }
          }
        } catch (error) {
          rollback();
          throw error;
        }
      }
    }
    if (draft.queued && this.#machine === machine && this.#id === threadId)
      void this.#refreshQueue();
  }

  #updateRecoveries(
    machine: Machine,
    id: string,
    change: (list: RecoveryDraft[]) => RecoveryDraft[],
  ) {
    let threads = this.#recoveryByMachine.get(machine);
    if (!threads) {
      threads = new Map();
      this.#recoveryByMachine.set(machine, threads);
    }
    const entries = change(threads.get(id) ?? []);
    if (entries.length) threads.set(id, entries);
    else threads.delete(id);
    if (this.#machine === machine && this.#id === id) this.recoveries = entries;
  }

  async editWaiting(id: string): Promise<void> {
    const machine = this.#machine;
    const threadId = this.#id;
    if (
      !machine ||
      !threadId ||
      this.pending ||
      this.awaitingHookReview ||
      !this.queued.some((item) => item.kind === "message" && item.id === id)
    )
      return;
    this.taking = this.editor(machine, threadId);
    this.error = undefined;
    this.pending++;
    try {
      const { data } = await machine.request<{ data: QueuedSubmission[] }>("thread/queue/take", {
        threadId,
        queuedSubmissionIds: [id],
      });
      const item = data.find((row) => row.id === id);
      if (!item) throw new Error("This message has already left the queue.");
      // A thread switch while take is pending must not redirect the removed message.
      this.#restore(machine, threadId, { ...item, queued: true });
    } catch (err) {
      if (this.#id === threadId && this.#machine === machine) this.error = errorText(err, true);
    } finally {
      this.taking = undefined;
      this.pending--;
      if (this.#id === threadId && this.#machine === machine) void this.#refreshQueue();
    }
  }

  async steerWaiting(id: string, expectedTurnId: string): Promise<void> {
    const machine = this.#machine;
    const threadId = this.#id;
    const item = this.queued.find((row) => row.kind === "message" && row.id === id);
    if (!machine || !threadId || !item || this.pending || this.awaitingHookReview) return;
    this.error = undefined;
    this.pending++;
    try {
      await this.#submitDraft(machine, threadId, { ...item, queued: false }, expectedTurnId);
      await machine.request("thread/queue/delete", { threadId, queuedSubmissionId: id });
    } catch (err) {
      if (this.#id === threadId && this.#machine === machine) this.error = errorText(err, true);
    } finally {
      this.pending--;
      if (this.#id === threadId && this.#machine === machine) void this.#refreshQueue();
    }
  }

  async recover(id: string, action: "edit" | "discard" | "retry"): Promise<void> {
    const machine = this.#machine;
    const threadId = this.#id;
    const draft = this.recoveries.find((entry) => entry.id === id);
    if (!machine || !threadId || !draft || this.pending) return;
    const replace = (next?: RecoveryDraft) =>
      this.#updateRecoveries(machine, threadId, (list) =>
        list.flatMap((entry) => (entry.id === id ? (next ? [next] : []) : [entry])),
      );
    if (action === "discard") return replace();
    if (this.awaitingHookReview) return;
    if (action === "edit") {
      this.#restore(machine, threadId, draft);
      return replace();
    }
    this.pending++;
    try {
      await this.#submitDraft(machine, threadId, draft, streams.current.activeTurnId);
      replace();
    } catch (err) {
      replace({ ...draft, error: errorText(err, true) });
    } finally {
      this.pending--;
    }
  }

  async #trySlashCommand(
    raw: string,
    { id, machine }: { id: string; machine: Machine },
    attachments: DraftAttachments,
    queue: boolean,
    skills?: SelectedSkill[],
    signal?: AbortSignal,
    actions?: SlashActions,
  ): Promise<{ handled: boolean; error?: string }> {
    const prefix = /^\s*(\/\S*)\s*/.exec(raw);
    if (!prefix) return { handled: false };
    const cmd = prefix[1].toLowerCase();
    const resolvedCmd = cmd === "/persistence" ? "/persistent" : cmd;
    const command = SLASH_COMMANDS.find(({ name }) => name === resolvedCmd);
    if (!command)
      return { handled: true, error: `Unknown command ${cmd}. Type / to see commands.` };

    if (!supportsCommand(command.name, streams.current.session))
      return { handled: true, error: `${cmd} is not available for this provider.` };
    const rest = raw.slice(prefix[0].length);
    const argument = "argument" in command ? command.argument : undefined;
    if (attachments.count && cmd !== "/btw" && cmd !== "/oneoff")
      return { handled: true, error: "This command does not accept attachments." };
    if (argument ? !rest : rest)
      return { handled: true, error: `Usage: ${cmd}${argument ? " " + argument : ""}` };

    switch (command.name) {
      case "/persistent":
        return {
          handled: true,
          error: await this.#togglePersistentMode({ id, machine }, signal, actions),
        };
      case "/away":
        try {
          const { state } = await machine.request<ThreadAwayModeResponse>(
            "thread/awayMode",
            { threadId: id, action: "toggle" },
            { signal },
          );
          if (this.#machine === machine && this.#id === id) this.#applyAwayMode(state);
          return { handled: true };
        } catch (err) {
          return { handled: true, error: errorText(err, true) };
        }
      case "/btw": {
        const main = this.#main ?? id;
        const question = rest.trimEnd();
        const input = toNativeUserInput(question, await attachments.read(), skills);
        let answers = this.#answersByMachine.get(machine);
        if (!answers) {
          answers = new Map();
          this.#answersByMachine.set(machine, answers);
        }
        let answer = answers.get(main);
        if (!answer) {
          answer = new SideAnswer(machine, main);
          answers.set(main, answer);
        }
        if (this.#machine === machine && this.#main === main) this.sideAnswer = answer;
        return { handled: true, error: await answer.ask(question, input) };
      }
      case "/compact":
        try {
          await machine.request(
            "thread/compact/start",
            {
              threadId: id,
              mode: queue ? "queue" : "continueInterrupted",
              contextResetRequestId: newClientMessageId(),
            },
            { signal },
          );
          return { handled: true };
        } catch (err) {
          return { handled: true, error: errorText(err, true) };
        }
      case "/autocompact": {
        const parsed = parseAutoCompactTokens(rest);
        if (!parsed.ok) return { handled: true, error: parsed.error };
        return {
          handled: true,
          error: await this.updateSettings({ modelContextWindow: parsed.tokens }, { id, machine }),
        };
      }
      case "/archive":
        if (!actions) return { handled: true, error: "Confirm archive first." };
        actions.archive();
        return { handled: true };
      case "/rewind":
        return { handled: true, error: actions ? actions.rewind() : "Choose a message first." };
      case "/oneoff":
        return {
          handled: true,
          error: actions
            ? await actions.oneOff(
                rest,
                attachments.read,
                skills?.map((skill) => ({ ...skill, start: skill.start - prefix[0].length })),
              )
            : "Open One-off from the composer.",
        };
      case "/context":
        if (actions?.openContext) {
          actions.openContext();
          return { handled: true };
        }
        return { handled: true, error: "Context breakdown is unavailable in this view." };
      case "/ps":
        streams.current.notice = "Active processes appear above the composer.";
        return { handled: true };
    }
  }

  async interrupt(): Promise<string | undefined> {
    const id = this.#id;
    const machine = this.#machine;
    const turnId = streams.current.activeTurnId;
    if (!id || !machine || !turnId) return "No active turn to interrupt.";
    this.pending++;
    try {
      const params: TurnInterruptParams = { threadId: id, turnId };
      await machine.request("turn/interrupt", params);
      return undefined;
    } catch (err) {
      return errorText(err, true);
    } finally {
      this.pending = Math.max(0, this.pending - 1);
    }
  }

  async rename(
    { machine, id }: { machine: Machine; id: string },
    name: string,
  ): Promise<string | undefined> {
    const stream = streams.current;
    const active = machine === this.#machine && id === this.#id;
    if (active) this.pending++;
    try {
      const params: ThreadSetNameParams = { threadId: id, name };
      await machine.request("thread/name/set", params);
      if (active && stream.session?.thread === id) {
        stream.session = { ...stream.session, title: name };
      }
      return undefined;
    } catch (err) {
      return errorText(err, true);
    } finally {
      if (active) this.pending = Math.max(0, this.pending - 1);
    }
  }

  async updateSettings(
    patch: Omit<ThreadSettingsUpdateParams, "threadId">,
    target?: { id: string; machine: Machine },
  ): Promise<string | undefined> {
    const id = this.#id;
    const machine = this.#machine;
    if (!id || !machine) return "Open a thread on an execution machine first.";
    if (target && (id !== target.id || machine !== target.machine)) {
      return undefined;
    }
    if (patch.effort && patch.effort !== PERSISTENT_EFFORT) {
      this.#rememberEffortBeforePersistent(machine, id, patch.effort);
    } else if (patch.effort === PERSISTENT_EFFORT) {
      const current = streams.current.session;
      if (current?.thread === id && current.effort && current.effort !== PERSISTENT_EFFORT) {
        this.#rememberEffortBeforePersistent(machine, id, current.effort as ReasoningEffort);
      }
    }
    this.pending++;
    try {
      const params: ThreadSettingsUpdateParams = { threadId: id, ...patch };
      await machine.request("thread/settings/update", params);
      return undefined;
    } catch (err) {
      return errorText(err, true);
    } finally {
      this.pending = Math.max(0, this.pending - 1);
    }
  }

  rememberEffortBeforePersistent(effort: string | undefined): void {
    const id = this.#id;
    const machine = this.#machine;
    if (!id || !machine || !effort || effort === PERSISTENT_EFFORT) return;
    this.#rememberEffortBeforePersistent(machine, id, effort as ReasoningEffort);
  }

  #rememberEffortBeforePersistent(
    machine: Machine,
    threadId: string,
    effort: ReasoningEffort,
  ): void {
    if (effort === PERSISTENT_EFFORT) return;
    let efforts = this.#effortBeforePersistent.get(machine);
    if (!efforts) this.#effortBeforePersistent.set(machine, (efforts = new Map()));
    efforts.set(threadId, effort);
  }

  async enablePersistentMode(
    model?: string,
    target?: { id: string; machine: Machine },
  ): Promise<string | undefined> {
    return this.updateSettings(
      model ? { model, effort: PERSISTENT_EFFORT } : { effort: PERSISTENT_EFFORT },
      target,
    );
  }

  async #togglePersistentMode(
    { id, machine }: { id: string; machine: Machine },
    signal?: AbortSignal,
    actions?: SlashActions,
  ): Promise<string | undefined> {
    let models: Model[];
    try {
      const response = await machine.request<ModelListResponse>(
        "model/list",
        { includeHidden: false, threadId: id },
        { signal },
      );
      models = response.data ?? [];
    } catch (err) {
      return errorText(err, true);
    }
    if (signal?.aborted || this.#id !== id || this.#machine !== machine) {
      return undefined;
    }
    const session = streams.current.session?.thread === id ? streams.current.session : undefined;
    const currentModel = session?.model ?? "";
    const currentEffort = session?.effort ?? "";
    if (currentEffort === PERSISTENT_EFFORT) {
      const model = models.find((item) => item.id === currentModel || item.model === currentModel);
      const previous = this.#effortBeforePersistent.get(machine)?.get(id);
      const next = resolveEffortAfterPersistent(model, previous);
      if (!next) {
        return `No non-persistent reasoning effort is available for ${currentModel || "the current model"}.`;
      }
      return this.updateSettings({ effort: next }, { id, machine });
    }
    const eligible = persistentModels(models);
    if (eligible.some((item) => item.id === currentModel || item.model === currentModel)) {
      if (currentEffort) {
        this.#rememberEffortBeforePersistent(machine, id, currentEffort as ReasoningEffort);
      }
      return this.updateSettings({ effort: PERSISTENT_EFFORT }, { id, machine });
    }
    if (!eligible.length) {
      return "No models support persistent mode.";
    }
    if (actions?.pickPersistentModel) {
      actions.pickPersistentModel(eligible);
      return undefined;
    }
    return "Choose a model for persistent mode from the composer.";
  }

  async fork({
    machine,
    id,
  }: {
    machine: Machine;
    id: string;
  }): Promise<{ id: string } | { error: string }> {
    const active = machine === this.#machine && id === this.#id;
    if (active) this.pending++;
    try {
      const response = await machine.request<ThreadForkResponse>("thread/fork", {
        threadId: id,
        lastTurnId: null,
      });
      return { id: response.thread.id };
    } catch (err) {
      return { error: errorText(err, true) };
    } finally {
      if (active) this.pending = Math.max(0, this.pending - 1);
    }
  }

  async revert(
    machine: Machine,
    threadId: string,
    beforeTurnId: string,
    beforeItemId: string | null,
    changeIds: string[] | null,
  ): Promise<string | undefined> {
    if (machine !== this.#machine || threadId !== this.#id || streams.current.activeTurnId)
      return "The selected thread is no longer idle and open.";
    this.pending++;
    try {
      await machine.request<ThreadRevertResponse>("thread/revert", {
        threadId,
        beforeTurnId,
        beforeItemId,
        ...(changeIds ? { expectedChangeIds: changeIds } : {}),
      });
      return undefined;
    } catch (err) {
      return errorText(err, true);
    } finally {
      this.pending = Math.max(0, this.pending - 1);
    }
  }

  answerSecret(approval: Approval, secret: string | null): string | undefined {
    const machine = this.#machine;
    if (approval.method !== "shellGuard/requestSecret" || this.prompts.approvals[0] !== approval)
      return "This prompt is no longer available.";
    if (secret !== null && !approval.canProvide) return "Authenticate in the terminal.";
    if (
      !machine ||
      machine.connection !== "open" ||
      !machine.respondSecret(approval.request, secret)
    )
      return "Could not send your answer. Check the connection and try again.";
    this.#removePrompt(approval.id);
  }

  async decideApproval(
    approval: Approval,
    choiceIndex: number,
    reason = "",
  ): Promise<string | undefined> {
    const machine = this.#machine;
    if (!machine || machine.connection !== "open") {
      return "Wait for this machine to reconnect before answering.";
    }
    if (this.prompts.approvals[0] !== approval) return "This approval is no longer available.";
    const choice = approval.choices.find((c) => c.id === choiceIndex);
    if (!choice) return "This approval choice is no longer available.";
    if (approval.method === "hooks/trust") {
      const signal = this.#hookReview?.signal;
      if (!signal) return "This approval is no longer available.";
      if (choice.decision === "accept") {
        const { threadId, key, currentHash } = approval;
        const params: HooksTrustParams = { threadId, key, currentHash };
        try {
          await machine.request("hooks/trust", params, { signal });
        } catch (error) {
          if (!signal.aborted) return `Could not save hook trust: ${errorText(error, true)}`;
        }
        if (signal.aborted) return;
      }
    } else if (approval.method === "item/commandExecution/requestApproval") {
      const response: CommandExecutionRequestApprovalResponse = { decision: choice.decision };
      machine.respond(approval.requestId, response);
    } else if (approval.method === "item/fileChange/requestApproval") {
      const response: FileChangeRequestApprovalResponse = { decision: choice.decision };
      machine.respond(approval.requestId, response);
    } else if (approval.method === "mcpServer/elicitation/request") {
      const response: McpServerElicitationRequestResponse = {
        action: choice.decision === "acceptForSession" ? "accept" : choice.decision,
        content: null,
        _meta: choice.decision === "acceptForSession" ? { persist: "session" } : null,
      };
      machine.respond(approval.requestId, response);
    } else if (approval.method === "shellGuard/requestApproval") {
      const response: ShellGuardRequestApprovalResponse = {
        decision: choice.decision,
        reason: choice.decision === "decline" && reason.trim() ? reason.trim() : null,
      };
      machine.respond(approval.requestId, response);
    }
    this.#removePrompt(approval.id);
    return undefined;
  }

  async answerQuestions(
    call: QuestionCall,
    answers: QuestionAnswer[],
    signal: AbortSignal,
  ): Promise<string | undefined> {
    const machine = this.#machine;
    if (!machine || machine.connection !== "open") {
      return "Wait for this machine to reconnect before answering.";
    }
    if (call.secretBlocked || call.questions.some((q) => q.isSecret)) {
      return "Secret prompts can only be answered locally on the execution machine.";
    }
    const replies: QuestionReply[] = [];
    const asyncUploads: Attachment[] = [];
    const payload: ToolRequestUserInputResponse = { answers: [] };
    for (const answer of answers) {
      const id = answer.question;
      const entry: QuestionReply = answer.skip
        ? { id, skipped: true }
        : answer.choice === undefined
          ? { id, other: answer.text ?? "" }
          : { id, choice: answer.choice, ...(answer.note ? { note: answer.note } : {}) };
      const uploads = answer.items?.length
        ? await prepareAttachments(answer.items, signal, () => {})
        : [];
      if (call.requestId === undefined) {
        replies.push(
          "other" in entry && !entry.other.trim() && uploads.length
            ? { ...entry, other: "[Image 1]" }
            : entry,
        );
        asyncUploads.push(...uploads);
      } else {
        const images = uploads.flatMap((item) =>
          item.source === "upload"
            ? [`data:${item.mime || inferImageMime(item.name)};base64,${item.data}`]
            : [],
        );
        payload.answers.push(images.length ? { ...entry, images } : entry);
      }
    }
    signal.throwIfAborted();
    if (machine !== this.#machine || call.threadId !== this.#id || machine.connection !== "open")
      return "Wait for this machine to reconnect before answering.";
    if (call.requestId === undefined) {
      if (this.awaitingHookReview) return "Review hook trust before sending input.";
      const stream = streams.current;
      const pending = stream.main.questions.find((candidate) => candidate.id === call.id);
      if (
        stream.machine !== machine ||
        stream.threadId !== call.threadId ||
        !pending ||
        !replies.length ||
        replies.some((reply) => !pending.questions.some((q) => q.id === reply.id))
      )
        return "This question is no longer available.";
      const input = toNativeUserInput(questionReplyText(replies), asyncUploads);
      try {
        await this.#submitDraft(
          machine,
          call.threadId,
          {
            id: newClientMessageId(),
            input,
            queued: false,
          },
          stream.activeTurnId,
          signal,
        );
        return undefined;
      } catch (error) {
        return errorText(error, true);
      }
    }
    if (answers.some((answer) => answer.items?.length) && !this.prompts.questions.includes(call))
      return "This question is no longer available.";
    machine.respond(call.requestId, payload);
    this.#removePrompt(call.id);
    return undefined;
  }
}

export const semantic = new ThreadControl();

function isThreadNotFound(err: unknown): boolean {
  return (
    err instanceof TransportError &&
    err.kind === "refused" &&
    /\bthread not found\b/i.test(err.message)
  );
}
