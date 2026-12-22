import { untrack } from "svelte";
import {
  acp,
  acpSessionKey,
  acpThreadStateId,
  type AcpDraftImage,
  type AcpDraftTextAttachment,
  type AcpMachineState,
  type AcpSessionState,
} from "./acp.svelte";
import {
  acpCatalogToModels,
  parseAcpFigureSegments,
  projectAcpTranscript,
  type AcpCatalogView,
  type AcpFigureLookup,
  type AcpProjectedTranscript,
  type AcpProjectionState,
} from "./acp-projection";
import type { AcpPendingPermission } from "./acp-transport";
import { prepareAttachments } from "./attachments";
import type { Machine } from "./hub.svelte";
import type {
  Agent,
  DeliveryState,
  Entry,
  QuestionCall,
  Roster,
  Session,
  Status,
} from "./protocol";
import { questionReplyText, type QuestionReply } from "./questions";
import type { QuestionAnswer } from "./semantic.svelte";
import type { Connection } from "./transport";

export interface AcpStreamFixture {
  agentLabel?: string;
  agentKind?: "agy" | "acp";
  title?: string;
  cwd?: string;
  contextWindow?: number;
  contextWindowPercent?: number;
  projection: AcpProjectionState;
  figures?: Record<string, AcpFigureLookup>;
  activeTurn?: boolean;
  activeTurnId?: string;
  turnStartedAt?: number;
  lastActivityAt?: number;
  latestDelivery?: { itemId: string; clientId?: string; state: DeliveryState; error?: string };
  error?: string;
}

const ACP_TRANSCRIPT_PAGE_SIZE = 40;

export class AcpStreamAdapter {
  readonly isAcp = true as const;
  readonly machine: Machine;
  readonly agentId: string;
  readonly threadId: string;
  readonly #fixture?: AcpStreamFixture;
  scroll?: { top: number; pinned: boolean; anchor?: { id: string; offset: number } };
  readonly loadingEarlier = false;
  readonly jumps = 0;
  readonly live = [] as const;
  readonly processes = [] as const;
  readonly review = null;
  readonly reviewOverview = undefined;
  readonly gone = undefined;
  readonly notice = undefined;
  readonly retryNotice = undefined;
  readonly input = undefined;
  #cachedProj?: AcpProjectionState;
  #cachedActiveTurnId?: string;
  #cachedVisibleTail?: number;
  #cachedFigVersion = -1;
  #cachedTranscript?: AcpProjectedTranscript;

  constructor(machine: Machine, agentId: string, sessionId: string, fixture?: AcpStreamFixture) {
    this.machine = machine;
    this.agentId = agentId;
    this.threadId = sessionId;
    this.#fixture = fixture;
  }

  get machineState(): AcpMachineState | undefined {
    if (this.#fixture) return undefined;
    return acp.machines.get(this.machine.id);
  }

  get liveSession(): AcpSessionState | undefined {
    if (this.#fixture) return undefined;
    return this.machineState?.sessions.get(acpSessionKey(this.agentId, this.threadId));
  }

  get agentInfo() {
    return this.machineState?.agents.find((a) => a.id === this.agentId);
  }

  get agentLabel(): string {
    return this.#fixture?.agentLabel ?? this.agentInfo?.label ?? "Antigravity";
  }

  get agentKind(): "agy" | "acp" {
    return this.#fixture?.agentKind ?? this.agentInfo?.kind ?? "agy";
  }

  get projection(): AcpProjectionState | undefined {
    return this.#fixture?.projection ?? this.liveSession?.projection;
  }

  get connection(): Connection {
    if (this.#fixture) return "open";
    const c = this.machineState?.connection;
    if (c === "open" || c === "connecting") return c;
    return "lost";
  }

  get attached(): boolean {
    if (this.#fixture) return true;
    return !!this.liveSession?.attached;
  }

  get hydrating(): boolean {
    if (this.#fixture) return false;
    const s = this.liveSession;
    if (this.connection === "lost") return false;
    if (!s) return true;
    return !s.loaded && !s.error;
  }

  get activeTurn(): boolean {
    return this.#fixture ? !!this.#fixture.activeTurn : !!this.liveSession?.activeTurn;
  }

  get activeTurnId(): string | undefined {
    return this.#fixture ? this.#fixture.activeTurnId : this.liveSession?.activeTurnId;
  }

  get turnStartedAt(): number | undefined {
    return this.#fixture ? this.#fixture.turnStartedAt : this.liveSession?.turnStartedAt;
  }

  get lastActivityAt(): number | undefined {
    return this.#fixture ? this.#fixture.lastActivityAt : this.liveSession?.lastActivityAt;
  }

  get latestDelivery() {
    return this.#fixture ? this.#fixture.latestDelivery : this.liveSession?.latestDelivery;
  }

  get error(): string | undefined {
    return this.#fixture ? this.#fixture.error : this.liveSession?.error;
  }

  get pendingPermissions(): AcpPendingPermission[] {
    return this.projection?.pendingPermissions ?? [];
  }

  get catalog(): AcpCatalogView {
    const proj = this.projection;
    const hints = this.machineState?.agentConfigHints.get(this.agentId);
    return acpCatalogToModels({
      configOptions: proj?.configOptions.length ? proj.configOptions : hints?.configOptions,
      modes: proj?.modes ?? hints?.modes,
      models: proj?.models ?? hints?.models,
    });
  }

  get #visibleTail(): number | undefined {
    if (this.#fixture) return undefined;
    return this.liveSession?.visibleTail ?? ACP_TRANSCRIPT_PAGE_SIZE;
  }

  get transcript(): AcpProjectedTranscript {
    const proj = this.projection;
    if (!proj) return { entries: [], questions: [], hasEarlier: false };
    const figs =
      this.#fixture?.figures ?? this.machineState?.figures ?? new Map<string, AcpFigureLookup>();
    // Track reactive figure changes while caching projection across getters.
    let figVersion = 0;
    if (figs instanceof Map) {
      for (const f of figs.values()) {
        figVersion =
          (figVersion * 31 + (f.status === "ready" ? 3 : f.status === "error" ? 2 : 1)) | 0;
      }
    }
    const activeTurnId = this.activeTurnId;
    const visibleTail = this.#visibleTail;
    if (
      this.#cachedTranscript &&
      this.#cachedProj === proj &&
      this.#cachedActiveTurnId === activeTurnId &&
      this.#cachedVisibleTail === visibleTail &&
      this.#cachedFigVersion === figVersion
    ) {
      return this.#cachedTranscript;
    }
    const computed = projectAcpTranscript(proj, figs, activeTurnId, this.threadId, visibleTail);
    this.#cachedProj = proj;
    this.#cachedActiveTurnId = activeTurnId;
    this.#cachedVisibleTail = visibleTail;
    this.#cachedFigVersion = figVersion;
    this.#cachedTranscript = computed;
    return computed;
  }

  get hasEarlier(): boolean {
    return this.transcript.hasEarlier;
  }

  get transcriptEntries(): readonly Entry[] {
    return this.transcript.entries;
  }

  get questions(): readonly QuestionCall[] {
    return this.transcript.questions;
  }

  entry(seq: number): Entry | undefined {
    return this.transcriptEntries.find((e) => e.seq === seq);
  }

  async earlier(): Promise<boolean> {
    const session = this.liveSession;
    if (!session || !this.hasEarlier) return false;
    session.visibleTail = Math.min(
      session.projection.items.length,
      session.visibleTail + ACP_TRANSCRIPT_PAGE_SIZE,
    );
    return true;
  }

  get session(): Session {
    const cat = this.catalog;
    return {
      thread: this.threadId,
      title:
        this.#fixture?.title ??
        this.liveSession?.title ??
        this.projection?.title ??
        this.agentLabel,
      workspace: this.#fixture?.cwd ?? this.liveSession?.cwd ?? this.agentInfo?.defaultCwd,
      model: cat.currentModel || undefined,
      effort: (cat.currentEffort || undefined) as Session["effort"],
      permissionProfile: cat.currentMode || undefined,
    };
  }

  get status(): Status {
    const waitingPerm = this.pendingPermissions.length > 0;
    const waitingQuestion = this.questions.length > 0;
    return {
      running: this.activeTurn,
      text: waitingPerm
        ? "Waiting for permission"
        : waitingQuestion
          ? "Waiting for answer"
          : undefined,
      alert: !!this.error,
    };
  }

  get rootAgent(): Agent {
    const usage = this.projection?.usage;
    const configuredWindow = this.#fixture?.contextWindow ?? this.agentInfo?.contextWindow;
    const configuredPercent =
      this.#fixture?.contextWindowPercent ?? this.agentInfo?.contextWindowPercent;
    const reportedWindow = usage?.size;
    let window = reportedWindow;
    if (configuredPercent && configuredPercent > 0 && reportedWindow && reportedWindow > 0) {
      window = Math.round((reportedWindow * configuredPercent) / 100);
    } else if (configuredWindow && configuredWindow > 0) {
      window =
        reportedWindow && reportedWindow > 0
          ? Math.min(reportedWindow, configuredWindow)
          : configuredWindow;
    }
    const waiting = this.pendingPermissions.length > 0 || this.questions.length > 0;
    return {
      name: "/root",
      label: this.agentLabel,
      thread: this.threadId,
      state: waiting ? "waiting" : this.activeTurn ? "working" : this.error ? "error" : "idle",
      context: usage?.used,
      window,
      workSince: this.turnStartedAt,
    };
  }

  get roster(): Roster {
    return { total: 1, agents: [this.rootAgent] };
  }

  get byName(): ReadonlyMap<string, Agent> {
    return new Map([["/root", this.rootAgent]]);
  }

  get stateId(): string {
    return acpThreadStateId(this.agentId, this.threadId);
  }

  roleColor(): string | undefined {
    return undefined;
  }

  syncFigures(): void {
    const state = this.machineState;
    const proj = this.projection;
    if (!state || state.connection !== "open" || !proj) return;
    const tail = this.#visibleTail;
    const startIdx =
      tail !== undefined && tail > 0 && proj.items.length > tail ? proj.items.length - tail : 0;
    for (let idx = startIdx; idx < proj.items.length; idx++) {
      const item = proj.items[idx];
      if (item.kind === "assistant") {
        for (const seg of item.segments) {
          if (seg.kind === "figure" && seg.id) {
            untrack(() => state.loadFigure(seg.id!));
          }
        }
      } else if (item.kind === "tool_call") {
        if (item.codeMode?.figures?.length) {
          for (const fig of item.codeMode.figures) {
            untrack(() => state.loadFigure(fig.id));
          }
        }
        if (
          item.status !== "failed" &&
          item.mcp?.tool === "send_message_to_user_async" &&
          typeof item.mcp.args?.message === "string"
        ) {
          for (const seg of parseAcpFigureSegments(item.mcp.args.message)) {
            if (seg.kind === "figure" && seg.id) {
              untrack(() => state.loadFigure(seg.id!));
            }
          }
        }
      }
    }
  }

  async searchFiles(query: string, signal?: AbortSignal): Promise<string[]> {
    const state = this.machineState;
    const cwd = this.session.workspace;
    if (!state || !cwd) return [];
    return await state.searchFiles(cwd, query, signal);
  }

  async send(
    text: string,
    images: AcpDraftImage[] = [],
    textAttachments: AcpDraftTextAttachment[] = [],
  ): Promise<void> {
    const state = this.machineState;
    if (!state) return;
    await state.sendPrompt(this.agentId, this.threadId, text, images, textAttachments);
  }

  async cancel(): Promise<void> {
    const state = this.machineState;
    if (!state) return;
    await state.cancelTurn(this.agentId, this.threadId);
  }

  async setModel(modelId: string): Promise<void> {
    const state = this.machineState;
    if (!state) return;
    const cat = this.catalog;
    if (cat.modelConfigId) {
      await state.setConfigOption(this.agentId, this.threadId, cat.modelConfigId, modelId);
    }
  }

  async setEffort(level: string): Promise<void> {
    const state = this.machineState;
    if (!state) return;
    const cat = this.catalog;
    if (cat.effortConfigId) {
      await state.setConfigOption(this.agentId, this.threadId, cat.effortConfigId, level);
    }
  }

  async setMode(modeId: string): Promise<void> {
    const state = this.machineState;
    if (!state) return;
    const cat = this.catalog;
    if (cat.modeConfigId) {
      await state.setConfigOption(this.agentId, this.threadId, cat.modeConfigId, modeId);
    } else {
      await state.setMode(this.agentId, this.threadId, modeId);
    }
  }

  async answerQuestions(
    call: QuestionCall,
    answers: QuestionAnswer[],
    signal: AbortSignal,
  ): Promise<string | undefined> {
    if (this.connection !== "open") {
      return "Wait for this machine to reconnect before answering.";
    }
    const replies: QuestionReply[] = [];
    const images: AcpDraftImage[] = [];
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
      for (const item of uploads) {
        if (item.source === "upload") {
          const mimeType = item.mime || "image/png";
          images.push({
            id: `${id}:${images.length}`,
            name: item.name || "image.png",
            data: item.data,
            mimeType,
            previewUrl: `data:${mimeType};base64,${item.data}`,
          });
        }
      }
      replies.push(
        "other" in entry && !entry.other.trim() && uploads.length
          ? { ...entry, other: "[Image 1]" }
          : entry,
      );
    }
    signal.throwIfAborted();
    const pending = this.questions.find((candidate) => candidate.id === call.id);
    if (
      !pending ||
      !replies.length ||
      replies.some((reply) => !pending.questions.some((q) => q.id === reply.id))
    ) {
      return "This question is no longer available.";
    }
    try {
      await this.send(questionReplyText(replies), images);
      return undefined;
    } catch (error) {
      return error instanceof Error ? error.message : String(error);
    }
  }

  async respondPermission(requestId: string, optionId?: string): Promise<void> {
    const state = this.machineState;
    if (!state) return;
    await state.respondPermission(this.agentId, this.threadId, requestId, optionId ?? "");
  }
}
