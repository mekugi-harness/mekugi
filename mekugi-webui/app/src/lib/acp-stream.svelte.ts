import { untrack } from "svelte";
import {
  acpSessionKey,
  AcpThreadActions,
  type AcpDraftImage,
  type AcpDraftTextAttachment,
  type AcpSessionState,
} from "./acp.svelte";
import {
  acpCatalogToModels,
  asyncMessages,
  parseAcpFigureSegments,
  projectAcpTranscript,
  type AcpCatalogView,
  type AcpFigureLookup,
  type AcpProjectedTranscript,
  type AcpProjectionState,
  extractThoughtFirstLine,
} from "./acp-projection";
import type {
  AcpContentBlock,
  AcpPendingPermission,
  AcpQueuedMessage,
  AcpSessionCapabilities,
  AcpSessionProcess,
  AcpSessionSubagent,
} from "./acp-transport";
import { prepareAttachments } from "./attachments";
import { hub, type Machine, type UnreadPosition } from "./hub.svelte";
import type {
  Agent,
  BackgroundTerminal,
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
  sessionCapabilities?: AcpSessionCapabilities;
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
  runtimeActivity?: string;
  runtimeWorking?: boolean;
  subagents?: AcpSessionSubagent[];
  processes?: AcpSessionProcess[];
  queued?: AcpQueuedMessage[];
  latestDelivery?: { itemId: string; clientId?: string; state: DeliveryState; error?: string };
  error?: string;
}

export class AcpStreamAdapter extends AcpThreadActions {
  readonly isAcp = true as const;
  readonly #fixture?: AcpStreamFixture;
  scroll?: { top: number; pinned: boolean; anchor?: { id: string; offset: number } };
  readonly jumps = 0;
  readonly live = [] as const;
  readonly review = null;
  readonly reviewOverview = undefined;
  readonly gone = undefined;
  readonly notice = undefined;
  readonly retryNotice = undefined;
  readonly input = undefined;
  #cachedProj?: AcpProjectionState;
  #cachedActive = false;
  #cachedActiveTurnId?: string;
  #cachedAgentKind?: string;
  #cachedFigVersion = -1;
  #cachedTranscript?: AcpProjectedTranscript;
  #cachedEntryBySeq?: Map<number, Entry>;

  constructor(machine: Machine, agentId: string, sessionId: string, fixture?: AcpStreamFixture) {
    super(machine, agentId, sessionId, undefined, fixture);
    this.#fixture = fixture;
  }

  override get workspace() {
    return this.session.workspace;
  }

  get liveSession(): AcpSessionState | undefined {
    if (this.#fixture) return undefined;
    return this.machineState?.sessions.get(acpSessionKey(this.agentId, this.threadId));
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

  get loadingEarlier(): boolean {
    return this.#fixture ? false : !!this.liveSession?.loadingEarlier;
  }

  get runtimeFlags(): readonly string[] {
    return this.projection?.runtimeFlags ?? [];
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
    const active = this.activeTurn;
    if (
      this.#cachedTranscript &&
      this.#cachedProj === proj &&
      this.#cachedAgentKind === this.agentKind &&
      this.#cachedActive === active &&
      this.#cachedActiveTurnId === this.activeTurnId &&
      this.#cachedFigVersion === figVersion
    ) {
      return this.#cachedTranscript;
    }
    // Bridge snapshots use different item IDs from optimistic sends. Keep
    // RPC correlation on the session and use the visible turn for rendering.
    let activeTurnId = this.activeTurnId;
    if (active && this.agentKind === "agy") {
      for (let i = proj.items.length - 1; i >= 0; i--) {
        if (proj.items[i].kind !== "user") continue;
        activeTurnId = proj.items[i].id;
        break;
      }
    }
    const computed = projectAcpTranscript(
      proj,
      figs,
      activeTurnId,
      this.threadId,
      undefined,
      this.agentKind,
    );
    this.#cachedAgentKind = this.agentKind;
    this.#cachedProj = proj;
    this.#cachedActive = active;
    this.#cachedActiveTurnId = this.activeTurnId;
    this.#cachedFigVersion = figVersion;
    this.#cachedTranscript = computed;
    this.#cachedEntryBySeq = undefined;
    return computed;
  }

  get hasEarlier(): boolean {
    if (this.#fixture) return this.transcript.hasEarlier;
    return !!this.liveSession?.hasEarlier;
  }

  get transcriptEntries(): readonly Entry[] {
    return this.transcript.entries;
  }

  get followUp(): Entry | undefined {
    const offer = this.transcript.latestFollowUp;
    if (
      !offer?.followUps ||
      (!this.#fixture && !this.liveSession?.followUpSource) ||
      this.connection !== "open" ||
      !this.attached ||
      this.hydrating ||
      this.error ||
      this.status.running ||
      this.queued.length ||
      this.pendingPermissions.length ||
      this.questions.length
    )
      return;
    const stop = this.liveSession?.stopReason;
    if (!stop || stop === "end_turn") return offer;
  }

  get questions(): readonly QuestionCall[] {
    return this.transcript.questions;
  }

  entry(seq: number): Entry | undefined {
    const entries = this.transcript.entries;
    if (!entries.length) return undefined;
    let index = this.#cachedEntryBySeq;
    if (!index) {
      index = new Map<number, Entry>();
      for (const entry of entries) index.set(entry.seq, entry);
      this.#cachedEntryBySeq = index;
    }
    return index.get(seq);
  }

  unreadEntry({ itemId }: UnreadPosition): Entry | undefined {
    // ACP projects one message or tool receipt into several text/figure rows.
    let latest: Entry | undefined;
    for (const entry of this.transcriptEntries) {
      if (entry.kind !== "final" && entry.kind !== "figure") continue;
      if (itemId && entry.itemId?.startsWith(itemId + ":")) return entry;
      latest = entry;
    }
    if (!itemId || !this.hasEarlier) return latest;
  }

  async earlier(): Promise<boolean> {
    if (this.#fixture || !this.hasEarlier) return false;
    return (await this.machineState?.loadEarlierSession(this.agentId, this.threadId)) ?? false;
  }

  get session(): Session {
    const cat = this.catalog;
    return {
      thread: this.threadId,
      title:
        this.#fixture?.title ??
        this.machineState?.localTitle(
          this.agentId,
          hub.threadState(this.machine.id, this.stateId)?.alias,
        ) ??
        this.liveSession?.title ??
        this.projection?.title ??
        this.agentLabel,
      workspace: this.#fixture?.cwd ?? this.liveSession?.cwd ?? this.agentInfo?.defaultCwd,
      model: cat.currentModel || undefined,
      effort: (cat.currentEffort || undefined) as Session["effort"],
      permissionProfile: cat.currentMode || undefined,
    };
  }

  get rawSubagents(): readonly AcpSessionSubagent[] {
    return this.#fixture?.subagents ?? this.liveSession?.subagents ?? [];
  }

  get rawProcesses(): readonly AcpSessionProcess[] {
    return this.#fixture?.processes ?? this.liveSession?.processes ?? [];
  }

  get processes(): readonly BackgroundTerminal[] {
    const out: BackgroundTerminal[] = [];
    const seen = new Set<string>();
    for (const proc of this.rawProcesses) {
      const key = `${proc.mcpSessionId ?? ""}:${proc.processId}`;
      if (seen.has(key)) continue;
      seen.add(key);
      out.push({
        threadId: this.threadId,
        processId: proc.processId,
        turnId: proc.mcpSessionId ?? "",
        itemId: proc.stoppable ? "stoppable" : "readonly",
        command: proc.command,
      });
    }
    return out;
  }

  async stopProcess(process: BackgroundTerminal): Promise<string | undefined> {
    if (this.#fixture) return undefined;
    if (process.itemId !== "stoppable" || !process.turnId) {
      return "This process is managed by an external agent session and cannot be stopped here.";
    }
    const state = this.machineState;
    if (!state) return "Machine is not connected.";
    return await state.stopProcess(this.agentId, this.threadId, process.turnId, process.processId);
  }

  get #inProgressActivity(): string | undefined {
    const items = this.projection?.items;
    if (!items?.length) return undefined;
    for (let i = items.length - 1; i >= 0; i--) {
      const item = items[i];
      if (
        item.kind === "tool_call" &&
        (item.status === "in_progress" || item.status === "pending")
      ) {
        if (item.codeMode) return "Running Code Mode";
        if (item.mcp?.tool) return `Running ${item.mcp.tool}`;
        return item.title ? item.title : "Running tool";
      }
      if (item.kind === "thought" && item.streaming) return "Thinking";
      if (item.kind === "assistant" && item.streaming) return "Writing";
    }
    return undefined;
  }

  get subagentRoster(): readonly Agent[] {
    const out: Agent[] = [];
    const byId = new Map<string, Agent>();
    for (const sub of this.rawSubagents) {
      const agent: Agent = {
        name: sub.name,
        label: sub.label,
        depth: 1,
        role: sub.role,
        thread: sub.id,
        state: sub.state,
        activity: sub.activity,
        context: sub.context,
        window: sub.window,
        lastResponse: sub.lastResponse,
      };
      out.push(agent);
      byId.set(sub.id, agent);
    }

    // Fallback projection from invoke_subagent / manage_subagents tool calls
    // for non-agy ACP agents or fixtures without server-discovered subagents.
    const items = this.projection?.items;
    if (items?.length) {
      const killedIds = new Set<string>();
      let killedAll = false;
      for (const item of items) {
        if (item.kind !== "tool_call" || item.status === "failed") continue;
        const nameLower = (item.title || "").toLowerCase();
        const rawIn =
          item.rawInput && typeof item.rawInput === "object"
            ? (item.rawInput as Record<string, unknown>)
            : undefined;
        if (nameLower.includes("manage_subagents") || rawIn?.Action) {
          const action =
            typeof rawIn?.Action === "string" ? rawIn.Action.replace(/^"|"$/g, "") : "";
          if (action === "kill_all") {
            killedAll = true;
          } else if (action === "kill" && Array.isArray(rawIn?.ConversationIds)) {
            for (const cid of rawIn.ConversationIds) {
              if (typeof cid === "string") killedIds.add(cid.replace(/^"|"$/g, ""));
            }
          }
        }
      }
      for (const item of items) {
        if (item.kind !== "tool_call") continue;
        const nameLower = (item.title || "").toLowerCase();
        const rawIn =
          item.rawInput && typeof item.rawInput === "object"
            ? (item.rawInput as Record<string, unknown>)
            : undefined;
        if (!nameLower.includes("invoke_subagent") && !rawIn?.TypeName && !rawIn?.Role) {
          continue;
        }
        let convId: string | undefined;
        if (item.outputText) {
          const m = /"conversationId"\s*:\s*"([^"]+)"/.exec(item.outputText);
          if (m?.[1]) convId = m[1];
        }
        if (convId && byId.has(convId)) continue;
        const role =
          (typeof rawIn?.Role === "string" && rawIn.Role.replace(/^"|"$/g, "").trim()) ||
          (typeof rawIn?.TypeName === "string" && rawIn.TypeName.replace(/^"|"$/g, "").trim()) ||
          "Subagent";
        const typeName =
          typeof rawIn?.TypeName === "string"
            ? rawIn.TypeName.replace(/^"|"$/g, "").trim()
            : undefined;
        const slug = role
          .toLowerCase()
          .replace(/[^a-z0-9]+/g, "-")
          .replace(/^-|-$/g, "");
        const idKey = convId ?? item.toolCallId;
        if (byId.has(idKey)) continue;
        const isKilled = killedAll || (!!convId && killedIds.has(convId));
        const agent: Agent = {
          name: `/root/${slug || "subagent"}`,
          label: role,
          depth: 1,
          role: typeName,
          thread: convId,
          nonAttachable: !convId,
          state:
            item.status === "failed"
              ? "error"
              : isKilled
                ? "done"
                : item.status === "in_progress" || item.status === "pending"
                  ? "working"
                  : "idle",
        };
        out.push(agent);
        byId.set(idKey, agent);
      }
    }
    return out;
  }

  // The current turn's latest thought, held while later tools run. A turn
  // started elsewhere reports through the runtime before its items arrive.
  get #latestThought(): string | undefined {
    if (!this.activeTurn && !this.#inProgressActivity) return undefined;
    const items = this.projection?.items ?? [];
    for (let i = items.length - 1; i >= 0 && items[i].kind !== "user"; i--) {
      const item = items[i];
      if (item.kind === "thought" && item.text.trim()) return extractThoughtFirstLine(item.text);
    }
    return undefined;
  }

  get #effectiveWorking(): boolean {
    if (this.activeTurn) return true;
    if (this.#fixture?.runtimeWorking ?? this.liveSession?.runtimeWorking) return true;
    if (this.#inProgressActivity) return true;
    if (this.subagentRoster.some((a) => a.state === "working")) return true;
    return false;
  }

  get #effectiveActivity(): string | undefined {
    const operation =
      this.#inProgressActivity ||
      (this.#fixture?.runtimeActivity ?? this.liveSession?.runtimeActivity);
    // Waits explain the thread better than its last thought.
    if (operation?.startsWith("Waiting")) return operation;
    const thought = this.#latestThought;
    if (operation) return thought ?? operation;
    const workingSubs = this.subagentRoster.filter((a) => a.state === "working");
    if (workingSubs.length === 1) {
      const sub = workingSubs[0];
      return sub.activity ? `${sub.label}: ${sub.activity}` : `Waiting for ${sub.label}`;
    }
    if (workingSubs.length > 1) {
      return `Waiting for ${workingSubs.length} subagents`;
    }
    if (thought) return thought;
    if (this.processes.length === 1) {
      return `Running ${this.processes[0].command}`;
    }
    if (this.processes.length > 1) {
      return `Running ${this.processes.length} processes`;
    }
    return undefined;
  }

  get status(): Status {
    const waitingPerm = this.pendingPermissions.length > 0;
    const waitingQuestion = this.questions.length > 0;
    return {
      running: this.#effectiveWorking,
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
    let window = usage?.size;
    // Fixture-only override for Storybook stories; live sessions receive the
    // exact resolved window (350k/env for bridge-started sessions, actual model
    // window for already-running sessions) directly from acpbridge.
    if (this.#fixture) {
      const configuredWindow = this.#fixture.contextWindow;
      const configuredPercent = this.#fixture.contextWindowPercent;
      if (configuredPercent && configuredPercent > 0 && window && window > 0) {
        window = Math.round((window * configuredPercent) / 100);
      } else if (configuredWindow && configuredWindow > 0) {
        window = window && window > 0 ? Math.min(window, configuredWindow) : configuredWindow;
      }
    }
    if (usage?.used !== undefined && window !== undefined && usage.used > window) {
      window = usage.used;
    }
    const waiting = this.pendingPermissions.length > 0 || this.questions.length > 0;
    const working = this.#effectiveWorking;
    return {
      name: "/root",
      label: this.agentLabel,
      thread: this.threadId,
      state: waiting ? "waiting" : working ? "working" : this.error ? "error" : "idle",
      activity: working ? this.#effectiveActivity : undefined,
      context: usage?.used,
      window,
      workSince: this.turnStartedAt,
    };
  }

  get roster(): Roster {
    const agents = [this.rootAgent, ...this.subagentRoster];
    return { total: agents.length, agents };
  }

  get byName(): ReadonlyMap<string, Agent> {
    const map = new Map<string, Agent>([["/root", this.rootAgent]]);
    for (const agent of this.subagentRoster) {
      map.set(agent.name, agent);
    }
    return map;
  }

  roleColor(): string | undefined {
    return undefined;
  }

  file(path: string, signal: AbortSignal): Promise<{ text: string }>;
  file(paths: string[], signal: AbortSignal): Promise<{ paths: string[] }>;
  async file(paths: string | string[], signal: AbortSignal) {
    const state = this.machineState;
    if (!state) throw new Error("The file's machine is disconnected.");
    return state.file(this.agentId, this.threadId, paths, signal);
  }

  async markdownImage(
    path: string,
    _itemId: string | undefined,
    signal: AbortSignal,
  ): Promise<Blob> {
    const state = this.machineState;
    if (!state) throw new Error("The image's machine is disconnected.");
    return state.markdownImage(this.agentId, this.threadId, path, signal);
  }

  syncFigures(): void {
    const state = this.machineState;
    const proj = this.projection;
    if (!state || state.connection !== "open" || !proj) return;
    for (const item of proj.items) {
      if (item.kind === "assistant") {
        for (const seg of item.segments) {
          if (seg.kind === "figure" && seg.id) {
            untrack(() => state.loadFigure(seg.id!));
          }
        }
      } else if (item.kind === "tool_call") {
        if (item.mekugiOps?.length) {
          for (const op of item.mekugiOps) {
            if (op.kind === "figure" && op.id) {
              untrack(() => state.loadFigure(op.id));
            }
          }
        }
        for (const message of asyncMessages(item)) {
          for (const seg of parseAcpFigureSegments(message)) {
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

  get queued(): AcpQueuedMessage[] {
    return this.#fixture?.queued ?? this.liveSession?.queued ?? [];
  }

  async sendFollowUp(query: string): Promise<void> {
    const state = this.machineState;
    const source = this.liveSession?.followUpSource;
    if (!state || !source || !this.followUp?.followUps?.actions.some((a) => a.query === query))
      throw new Error("This follow-up is no longer available.");
    await state.sendPrompt(this.agentId, this.threadId, query, [], [], [], source);
  }

  async send(
    text: string,
    images: AcpDraftImage[] = [],
    textAttachments: AcpDraftTextAttachment[] = [],
    queue = false,
    files: AcpContentBlock[] = [],
  ): Promise<void> {
    const state = this.machineState;
    if (!state) return;
    if (queue) {
      await state.queuePrompt(this.agentId, this.threadId, text, images, textAttachments, files);
      return;
    }
    await state.sendPrompt(this.agentId, this.threadId, text, images, textAttachments, files);
  }

  async takeQueued(id: string): Promise<AcpQueuedMessage | undefined> {
    const state = this.machineState;
    if (!state) return undefined;
    return await state.takeQueuedPrompt(this.agentId, this.threadId, id);
  }

  async steerQueued(id: string): Promise<void> {
    const state = this.machineState;
    if (!state) return;
    await state.steerQueuedPrompt(this.agentId, this.threadId, id);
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
