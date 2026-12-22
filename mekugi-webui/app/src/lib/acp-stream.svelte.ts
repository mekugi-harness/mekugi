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
  projectAcpToEntries,
  type AcpCatalogView,
  type AcpFigureLookup,
  type AcpProjectionState,
} from "./acp-projection";
import type { AcpPendingPermission } from "./acp-transport";
import type { Machine } from "./hub.svelte";
import type { Agent, DeliveryState, Entry, Roster, Session, Status } from "./protocol";
import type { Connection } from "./transport";

export interface AcpStreamFixture {
  agentLabel?: string;
  agentKind?: "agy" | "acp";
  title?: string;
  cwd?: string;
  projection: AcpProjectionState;
  figures?: Record<string, AcpFigureLookup>;
  activeTurn?: boolean;
  activeTurnId?: string;
  turnStartedAt?: number;
  lastActivityAt?: number;
  latestDelivery?: { itemId: string; clientId?: string; state: DeliveryState; error?: string };
  error?: string;
}

export class AcpStreamAdapter {
  readonly isAcp = true as const;
  readonly machine: Machine;
  readonly agentId: string;
  readonly threadId: string;
  readonly #fixture?: AcpStreamFixture;
  scroll?: { top: number; pinned: boolean; anchor?: { id: string; offset: number } };
  readonly hasEarlier = false;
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
    return !s || (s.loading && !s.loaded);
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

  get transcriptEntries(): readonly Entry[] {
    const proj = this.projection;
    if (!proj) return [];
    const figs =
      this.#fixture?.figures ?? this.machineState?.figures ?? new Map<string, AcpFigureLookup>();
    return projectAcpToEntries(proj, figs, this.activeTurnId);
  }

  entry(seq: number): Entry | undefined {
    return this.transcriptEntries.find((e) => e.seq === seq);
  }

  async earlier(): Promise<boolean> {
    return false;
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
    const waiting = this.pendingPermissions.length > 0;
    return {
      running: this.activeTurn,
      text: waiting ? "Waiting for permission" : undefined,
      alert: !!this.error,
    };
  }

  get rootAgent(): Agent {
    const usage = this.projection?.usage;
    const waiting = this.pendingPermissions.length > 0;
    return {
      name: "/root",
      label: this.agentLabel,
      thread: this.threadId,
      state: waiting ? "waiting" : this.activeTurn ? "working" : this.error ? "error" : "idle",
      context: usage?.used,
      window: usage?.size,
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
    for (const item of proj.items) {
      if (item.kind === "assistant") {
        for (const seg of item.segments) {
          if (seg.kind === "figure" && seg.id) {
            untrack(() => state.loadFigure(seg.id!));
          }
        }
      } else if (item.kind === "tool_call" && item.codeMode?.figures?.length) {
        for (const fig of item.codeMode.figures) {
          untrack(() => state.loadFigure(fig.id));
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

  async respondPermission(requestId: string, optionId?: string): Promise<void> {
    const state = this.machineState;
    if (!state) return;
    await state.respondPermission(this.agentId, this.threadId, requestId, optionId ?? "");
  }
}
