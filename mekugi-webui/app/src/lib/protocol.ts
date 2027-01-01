// Native app-server protocol types reused from codex-rs/app-server-protocol/schema/typescript
// plus lightweight UI projection types for the WebUI components.

import type { ReasoningEffort } from "@codex-protocol/ReasoningEffort";
import type { RequestId } from "@codex-protocol/RequestId";
import type { ServerRequest as NativeServerRequest } from "@codex-protocol/ServerRequest";
import type { ActivePermissionProfile } from "@codex-protocol/v2/ActivePermissionProfile";
import type { AskForApproval } from "@codex-protocol/v2/AskForApproval";
import type { AdditionalPermissionProfile } from "@codex-protocol/v2/AdditionalPermissionProfile";
import type { CommandExecutionApprovalDecision } from "@codex-protocol/v2/CommandExecutionApprovalDecision";
import type { QueuedSubmission } from "@codex-protocol/v2/QueuedSubmission";
import type { Thread as StableThread } from "@codex-protocol/v2/Thread";
import type { ThreadChangeTurn } from "@codex-protocol/v2/ThreadChangeTurn";
import type { ThreadExtra } from "@codex-protocol/v2/ThreadExtra";
import type { ItemApproval } from "@codex-protocol/v2/ItemApproval";
import type { ThreadItem } from "@codex-protocol/v2/ThreadItem";
import type { ThreadListResponse as StableThreadListResponse } from "@codex-protocol/v2/ThreadListResponse";
import type { ThreadReadState } from "@codex-protocol/v2/ThreadReadState";
import type { ThreadResumeResponse as StableThreadResumeResponse } from "@codex-protocol/v2/ThreadResumeResponse";
import type { ThreadStartResponse as StableThreadStartResponse } from "@codex-protocol/v2/ThreadStartResponse";
import type { Turn } from "@codex-protocol/v2/Turn";
import type { TurnSteerParams as StableTurnSteerParams } from "@codex-protocol/v2/TurnSteerParams";
import type { TurnsPage } from "@codex-protocol/v2/TurnsPage";
import type { UserInput } from "@codex-protocol/v2/UserInput";

export type { ClientNotification } from "@codex-protocol/ClientNotification";
export type { InitializeParams } from "@codex-protocol/InitializeParams";
export type { InitializeResponse } from "@codex-protocol/InitializeResponse";
export type { ServerNotification } from "@codex-protocol/ServerNotification";
export type { CommandExecutionRequestApprovalResponse } from "@codex-protocol/v2/CommandExecutionRequestApprovalResponse";
export type { ComposerPreset } from "@codex-protocol/v2/ComposerPreset";
export type { FileChangeRequestApprovalResponse } from "@codex-protocol/v2/FileChangeRequestApprovalResponse";
export type { GeminiAccount } from "@codex-protocol/v2/GeminiAccount";
export type { GetAccountRateLimitsResponse } from "@codex-protocol/v2/GetAccountRateLimitsResponse";
export type { FileUpdateChange } from "@codex-protocol/v2/FileUpdateChange";
export type { McpServerElicitationRequestResponse } from "@codex-protocol/v2/McpServerElicitationRequestResponse";
export type { ItemApproval } from "@codex-protocol/v2/ItemApproval";
export type { HookRunSummary } from "@codex-protocol/v2/HookRunSummary";
export type { Model } from "@codex-protocol/v2/Model";
export type { ModelListResponse } from "@codex-protocol/v2/ModelListResponse";
export type { PermissionProfileListResponse } from "@codex-protocol/v2/PermissionProfileListResponse";
export type { ProfileListResponse } from "@codex-protocol/v2/ProfileListResponse";
export type { ProfileSummary } from "@codex-protocol/v2/ProfileSummary";
export type { RateLimitSnapshot } from "@codex-protocol/v2/RateLimitSnapshot";
export type { RateLimitWindow } from "@codex-protocol/v2/RateLimitWindow";
export type { ShellGuardRequestSecretResponse } from "@codex-protocol/v2/ShellGuardRequestSecretResponse";
export type { ShellGuardRequestApprovalResponse } from "@codex-protocol/v2/ShellGuardRequestApprovalResponse";
export type { SkillsListResponse } from "@codex-protocol/v2/SkillsListResponse";
export type { ThreadChangeFileDiff } from "@codex-protocol/v2/ThreadChangeFileDiff";
export type { ThreadAwayModeState } from "@codex-protocol/v2/ThreadAwayModeState";
export type { ThreadAwayModeResponse } from "@codex-protocol/v2/ThreadAwayModeResponse";
export type { ThreadChangesReadResponse } from "@codex-protocol/v2/ThreadChangesReadResponse";
export type { ThreadFileSearchResponse } from "@codex-protocol/v2/ThreadFileSearchResponse";
export type { ThreadForkResponse } from "@codex-protocol/v2/ThreadForkResponse";
export type { ThreadListParams } from "@codex-protocol/v2/ThreadListParams";
export type { ThreadPresetsListResponse } from "@codex-protocol/v2/ThreadPresetsListResponse";
export type { ThreadPresetWriteParams } from "@codex-protocol/v2/ThreadPresetWriteParams";
export type { ThreadPresetWriteResponse } from "@codex-protocol/v2/ThreadPresetWriteResponse";
export type { ThreadReadResponse } from "@codex-protocol/v2/ThreadReadResponse";
export type { ThreadRevertResponse } from "@codex-protocol/v2/ThreadRevertResponse";
export type { ThreadSetNameParams } from "@codex-protocol/v2/ThreadSetNameParams";
export type { ThreadSettings } from "@codex-protocol/v2/ThreadSettings";
export type { ThreadStartParams } from "@codex-protocol/v2/ThreadStartParams";
export type { ThreadStatus } from "@codex-protocol/v2/ThreadStatus";
export type { ThreadTokenUsage } from "@codex-protocol/v2/ThreadTokenUsage";
export type { ToolRequestUserInputOption } from "@codex-protocol/v2/ToolRequestUserInputOption";
export type { ToolRequestUserInputResponse } from "@codex-protocol/v2/ToolRequestUserInputResponse";
export type { TurnInterruptParams } from "@codex-protocol/v2/TurnInterruptParams";
export type { TurnStartParams } from "@codex-protocol/v2/TurnStartParams";
export type { TurnStartResponse } from "@codex-protocol/v2/TurnStartResponse";
export type {
  AskForApproval,
  QueuedSubmission,
  ReasoningEffort,
  RequestId,
  ThreadItem,
  Turn,
  TurnsPage,
  UserInput,
};

export const protocolVersion = "9" as const;
export const subprotocol = "mekugi.control.v9" as const;

export type Thread = StableThread & { extra?: ThreadExtra | null };
export type ThreadResumeResponse = StableThreadResumeResponse & {
  activePermissionProfile?: ActivePermissionProfile | null;
  initialTurnsPage?: TurnsPage | null;
};
export type ThreadStartResponse = StableThreadStartResponse & {
  activePermissionProfile?: ActivePermissionProfile | null;
};
export type TurnSteerParams = StableTurnSteerParams & {
  responsesapiClientMetadata?: QueuedSubmission["responsesapiClientMetadata"];
};

export type BackgroundTerminal = {
  threadId: string;
  turnId: string;
  itemId: string;
  processId: string;
  command: string;
};

export type BackgroundTerminalsPage = {
  data: Omit<BackgroundTerminal, "threadId">[];
  nextCursor: string | null;
};

// WebUI RPC methods admitted by codex-rs/app-server/src/message_processor.rs
// (is_allowed_for_remote_human).
export type RemoteHumanMethod =
  | "initialize"
  | "account/rateLimits/read"
  | "model/list"
  | "permissionProfile/list"
  | "profile/list"
  | "skills/list"
  | "hooks/list"
  | "hooks/trust"
  | "featureUse/read"
  | "server/diagnostics"
  | "turn/start"
  | "turn/steer"
  | "turn/interrupt"
  | "thread/start"
  | "thread/resume"
  | "thread/fork"
  | "thread/archive"
  | "thread/delete"
  | "thread/unsubscribe"
  | "thread/name/set"
  | "thread/presets/list"
  | "thread/presets/write"
  | "thread/queue/add"
  | "thread/queue/shellCommand"
  | "thread/queue/list"
  | "thread/queue/take"
  | "thread/queue/delete"
  | "thread/settings/update"
  | "thread/awayMode"
  | "thread/compact/start"
  | "thread/shellCommand"
  | "thread/backgroundTerminals/list"
  | "thread/context/read"
  | "thread/backgroundTerminals/terminate"
  | "thread/revert"
  | "thread/revert/preview"
  | "thread/prediction/request"
  | "thread/sample/cancel"
  | "thread/list"
  | "thread/subtree/list"
  | "thread/changes/read"
  | "thread/files/search"
  | "thread/read"
  | "thread/turns/list";

// Experimental native RPC payloads whose Rust definitions are gated behind experimentalApi.
type CommandApprovalRequest = Extract<
  NativeServerRequest,
  { method: "item/commandExecution/requestApproval" }
>;
export type ServerRequest =
  | Exclude<NativeServerRequest, CommandApprovalRequest>
  | (CommandApprovalRequest & {
      params: {
        additionalPermissions?: AdditionalPermissionProfile | null;
        availableDecisions?: CommandExecutionApprovalDecision[] | null;
      };
    });

export type ThreadListResponse = StableThreadListResponse & {
  readStates?: Record<string, ThreadReadState> | null;
};

export type ThreadPredictionRequestResponse = { text: string | null };

export type ThreadSettingsUpdateParams = {
  threadId: string;
  model?: string | null;
  modelContextWindow?: number | null;
  effort?: ReasoningEffort | null;
  serviceTier?: string | null;
  permissions?: string;
  approvalPolicy?: AskForApproval | null;
  remoteWriteGuard?: boolean;
};

export type ThreadQueueAddParams = {
  threadId: string;
  input: Array<UserInput>;
  clientUserMessageId: string;
};

export type ThreadQueueListResponse = {
  data: Array<QueuedSubmission>;
  nextCursor?: string | null;
};

export type ContentResourceRequest = {
  thread: string;
  body?: ContentReference & { thread?: string };
};

export type ContentResourceResponse = {
  runPreview?: boolean;
  thread?: Thread;
  threadId?: string;
  turn?: Turn;
  turnId?: string;
  item?: ThreadItem;
};

export type ImageResourceRequest = {
  thread: string;
  body: {
    itemId?: string;
    index?: number;
    image: string;
  };
};

export type AttachmentImageResourceRequest = {
  thread?: string;
  body: {
    path: string;
    workspace?: string;
    probe?: boolean;
    markdown?: boolean;
    itemId?: string;
  };
};

export const GEMINI_WEB = "gemini-web";

export type GeminiSyncRequest = {
  cookies?: string;
  discoverAllAccounts?: boolean;
  selectedAuthUsers?: number[];
  selectedEmails?: string[];
  clear?: boolean;
  accountId?: string;
  body?: never;
};

export type ResourceRequest =
  | GeminiSyncRequest
  | ContentResourceRequest
  | { thread: string; body: { path: string } | { paths: string[] } }
  | ImageResourceRequest
  | AttachmentImageResourceRequest
  | { thread?: never; body?: never };

// --- UI projection types rendered by Svelte components ---

export type Status = {
  activeFlags?: import("@codex-protocol/v2/ThreadActiveFlag").ThreadActiveFlag[];
  text?: string;
  failure?: string;
  alert?: boolean;
  running?: boolean;
  completed?: number | null;
};

export type Listed = {
  nativeReceipt?: ThreadReadState;
  modelProvider?: Thread["modelProvider"];
  capabilities?: Thread["capabilities"];
  id: string;
  title?: string;
  description?: string;
  workspace?: string;
  branch?: string;
  started?: number;
  updated?: number;
  status: Status;
  waiting?: number;
};

export type Session = {
  modelProvider?: Thread["modelProvider"];
  capabilities?: Thread["capabilities"];
  thread: string;
  caller?: string;
  role?: string;
  title?: string;
  workspace?: string;
  started?: number;
  model?: string;
  effort?: string;
  serviceTier?: string;
  permissionProfile?: string | null;
  approvalPolicy?: string | null;
  approvalsReviewer?: string | null;
  remoteWriteGuard?: boolean | null;
};

export type Input = {
  reason?: string;
  stoppable?: boolean;
  waiting?: number;
};

export type AgentIdentity = {
  name: string;
  label: string;
  aliases: Array<string>;
};

export type TextSpan = {
  Start: number;
  End: number;
  Kind: number;
};

export type Traffic = {
  kind: string;
  from?: string;
  to?: string;
  otherRecipients?: string[];
  detail?: string;
  incoming?: boolean;
};

export type Read = {
  path: string;
  range?: string;
  ranges?: Array<string>;
  note?: string;
  nonFile?: boolean;
};

export type SearchDetail = {
  query: string;
  targets: Array<string>;
};

export type Change = {
  kind: string;
  verb?: string;
  label?: string;
  path?: string;
  from?: string;
  to?: string;
  code?: string;
  note?: string;
  footer?: string;
  added?: number;
  removed?: number;
  old?: Array<string>;
  new?: Array<string>;
  truncated?: boolean;
};

export type Hook = {
  event?: string;
  name?: string;
  message?: string;
  outcome?: string;
  status?: string;
  hasError?: boolean;
  blocked?: boolean;
  denied?: boolean;
};

export type QuestionSummary = {
  header?: string;
  question: string;
  text?: string;
  answer?: string;
  note?: string;
  skipped?: boolean;
  images?: QuestionAnswerImage[];
};

export type QuestionReplyAnchorItem = {
  label: string;
  answer?: string;
  skipped?: boolean;
};

export type QuestionReplyAnchor = {
  targetTurnId?: string;
  targetItemId?: string;
  targetSeq: number;
  items: QuestionReplyAnchorItem[];
};

export type QuestionAnswerImage = { itemId: string; index: number };

export type WaitTarget = {
  name: string;
  status?: string;
  role?: string;
  summary?: string;
};

export type Disclosure = {
  owner?: string;
};

export type ActivityApproval = ItemApproval | "pending";

export function itemApproval(item: ThreadItem): ItemApproval | undefined {
  return (
    item.approval ??
    (item.type === "commandExecution" && item.status === "declined" ? "denied" : undefined)
  );
}

export type Value = {
  params?: Array<Value>;
  failed?: boolean;
  kind?: string;
  verb?: string;
  batchExit?: boolean;
  label?: string;
  sources?: Array<string>;
  path?: string;
  autoReload?: boolean;
  approval?: ActivityApproval;
  code?: string;
  opaqueJSON?: boolean;
  codePreview?: string;
  detailCode?: string;
  detailsAvailable?: Disclosure | null;
  lang?: string;
  fenced?: boolean;
  body?: string;
  details?: string;
  summary?: string;
  reads?: Array<Read>;
  search?: SearchDetail;
  subsumed?: boolean;
  effect?: boolean;
  capture?: { itemId: string; path: string };
  observers?: string[];
  pending?: boolean;
  skipped?: boolean;
  hiddenEdits?: number;
  codeLines?: number;
  tailLines?: number;
  foldSource?: boolean;
  foldOutput?: boolean | "auto";
  duration?: number;
  thought?: number;
  workdir?: string;
  from?: string;
  to?: string;
  questions?: Array<QuestionSummary>;
  questionImages?: QuestionAnswerImage[];
  waits?: Array<WaitTarget>;
  waitReason?: string;
  waitTimeout?: string;
  exitCode?: number | null;
  editOutcome?: string;
  running?: boolean;
  live?: boolean;
  tail?: Array<string>;
  tailOmitted?: number;
  tailClipped?: boolean;
  sourceOmitted?: boolean;
  changes?: Array<Change>;
  hook?: Hook | null;
};

export type ContentReference = {
  runPreview?: true;
  turnId?: string;
  itemId?: string;
};

export type FollowUpActions = {
  message?: string;
  actions: { label: string; query: string }[];
};

export type Entry = {
  ui?: Extract<ThreadItem, { type: "agentMessage" }>["ui"];
  followUps?: FollowUpActions;
  sourceReceipts?: Value[];
  rowKey?: string;
  itemId?: string;
  turnId?: string;
  traffic?: Traffic | null;
  identities?: Array<AgentIdentity>;
  position: number;
  turn?: number;
  revision?: number;
  content?: ContentReference | null;
  autoContent?: boolean;
  retainedFileChange?: boolean;
  editItemIds?: Array<string>;
  spans?: Array<TextSpan>;
  spilled?: {
    preview: string;
    meta: string;
    bytes: number;
    lines: number;
  };
  images?: Array<string>;
  audio?: Array<string>;
  seq: number;
  agent?: string;
  kind?: string;
  outcome?: string;
  text?: string;
  observed?: number;
  running?: boolean;
  assignment?: boolean;
  assignmentTo?: string;
  assignmentText?: string;
  questionReply?: QuestionReplyAnchor;
  values?: Array<Value>;
};

export type AgentState = "working" | "waiting" | "error" | "done" | "idle" | "paused";

export type Agent = {
  name: string;
  label: string;
  aliases?: Array<string>;
  identities?: Array<AgentIdentity>;
  thread?: string;
  nonAttachable?: boolean;
  role?: string;
  depth?: number;
  state: AgentState;
  wait?: Value | null;
  activity?: string | null;
  turns?: number;
  roundtrips?: number;
  roundtripsPartial?: boolean;
  work?: number | null;
  workSince?: number;
  lastResponse?: number;
  lastCompleted?: number;
  cost?: number | null;
  tps?: number | null;
  costPartial?: boolean;
  inputTokens?: number | null;
  cachedInputTokens?: number | null;
  outputTokens?: number | null;
  reasoningOutputTokens?: number | null;
  usagePartial?: boolean;
  context?: number | null;
  window?: number;
  contextEstimated?: boolean;
  added?: number | null;
  removed?: number | null;
  skills?: Array<string>;
  items?: Array<string>;
};

export type Roster = {
  total: number;
  agents: Array<Agent>;
  added?: number;
  removed?: number;
};

export type Counts = {
  Added: number;
  Removed: number;
};

export type Origin = {
  Change: string;
  Caller: string;
  Source: string;
};

export type ReviewFile = {
  Path?: string;
  BeforePath?: string;
  AfterPath?: string;
  Action?: string;
  Diff: string;
  Binary?: boolean;
  Incomplete?: string;
  Added?: number;
  Removed?: number;
};

export type ReviewedFile = {
  key: string;
  path: string;
  status?: string;
  generated?: boolean;
  diff: ReviewFile;
  origins: Array<Origin>;
  counts: Counts;
};

export type CallerReview = {
  caller: string;
  count: number;
  counts: Counts;
};

export type ChangeTurn = ThreadChangeTurn;
export type ReviewPage = { files: ReviewedFile[]; cursor?: string };
export type ReadReview = (
  ids: string[],
  signal: AbortSignal,
  cursor?: string,
  capturePath?: string,
) => Promise<ReviewPage>;

export type SavedReview = {
  turns?: ChangeTurn[];
  caller: string;
  fileCount: number;
  filePaths?: Array<string>;
  workspace: string;
  coverage: string;
  callers: Array<CallerReview>;
  counts: {
    Callers: Record<string, Counts>;
    Net: Counts | null;
  };
  files: Array<ReviewedFile>;
};

export type Preview = {
  ID: string;
  Workspace: string;
  Caller: string;
  Turn?: string;
  Thread: string;
  Files: Array<ReviewFile>;
  Complete?: boolean;
  Settling?: boolean;
  SavedPath?: string;
  Status: string;
  Footer?: string;
  Tool?: string;
  Withdrawn?: boolean;
};

export type ApprovalChoice = {
  id: number;
  label: string;
  decision: "accept" | "acceptForSession" | "decline";
  deny?: boolean;
};

export type SecretRequest = Extract<ServerRequest, { method: "shellGuard/requestSecret" }>;

export type Approval = {
  id: string;
  threadId: string;
  agent?: string;
  title: string;
  subject?: string;
  details: Array<string>;
  choices: Array<ApprovalChoice>;
} & (
  | {
      requestId: RequestId;
      method:
        | "item/commandExecution/requestApproval"
        | "item/fileChange/requestApproval"
        | "mcpServer/elicitation/request"
        | "shellGuard/requestApproval";
    }
  | {
      method: "shellGuard/requestSecret";
      requestId: RequestId;
      request: SecretRequest;
      canProvide: boolean;
    }
  | { method: "hooks/trust"; requestId?: never; key: string; currentHash: string }
);

export type QuestionOptionPreview =
  | { kind: "text"; text: string }
  | { kind: "figure"; figure: string };

export type QuestionOption = {
  label: string;
  description?: string;
  preview?: QuestionOptionPreview;
  recommended?: boolean;
};

export type Question = {
  id: string;
  header?: string;
  question: string;
  /** Admitted display Markdown. Keep question identity and reply labels plain. */
  text?: string;
  isSecret?: boolean;
  options?: Array<QuestionOption>;
};

export type QuestionCall = {
  id: string;
  requestId?: RequestId;
  threadId: string;
  blocking: boolean;
  secretBlocked?: boolean;
  agent?: string;
  questions: Array<Question>;
};

export type Prompts = {
  questions: Array<QuestionCall>;
  approvals: Array<Approval>;
};

export type DeliveryState = "sending" | "sent" | "delivered" | "read" | "failed";

export type MessageDelivery = {
  state: DeliveryState;
  error?: string;
};

export type GeminiMode = "work" | "chat";

export type Start = {
  gemini?: { accountId: string; workspaceContext: boolean; mode?: GeminiMode };
  workspace?: string;
  profile?: string;
  model?: string;
  effort?: string;
};

export type Attachment = { placeholder?: string } & (
  | { source: "retained"; input: UserInput }
  | { source: "path"; path: string; fileReference?: boolean }
  | { source: "upload"; name: string; data: string; mime?: string }
  | { source: "textUpload"; name: string; data: string }
  | { source: "selection"; name: string; data: string; path?: string; inline?: boolean }
);
