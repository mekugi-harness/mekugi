<script lang="ts">
  import { onDestroy, tick, untrack } from "svelte";
  import CheckIcon from "@lucide/svelte/icons/check";
  import CircleAlertIcon from "@lucide/svelte/icons/circle-alert";
  import CircleIcon from "@lucide/svelte/icons/circle";
  import FilePenLineIcon from "@lucide/svelte/icons/file-pen-line";
  import FileTextIcon from "@lucide/svelte/icons/file-text";
  import SearchIcon from "@lucide/svelte/icons/search";
  import TerminalIcon from "@lucide/svelte/icons/terminal";
  import WrenchIcon from "@lucide/svelte/icons/wrench";
  import AgyMark from "./AgyMark.svelte";
  import Code from "./Code.svelte";
  import DiffView from "./DiffView.svelte";
  import DraftField from "./DraftField.svelte";
  import FigureView from "./FigureView.svelte";
  import MachineTarget from "./MachineTarget.svelte";
  import Markdown from "./Markdown.svelte";
  import Path from "./Path.svelte";
  import PromptBubble from "./PromptBubble.svelte";
  import ResponseCopy from "./ResponseCopy.svelte";
  import SessionTitle from "./SessionTitle.svelte";
  import {
    acp,
    acpThreadStateId,
    readImageFileAsAcpDraft,
    type AcpDraftImage,
    type AcpFigureState,
    type AcpSessionState,
  } from "./acp.svelte";
  import type {
    AcpAgentInfo,
    AcpConfigOption,
    AcpPendingPermission,
    AcpPermissionOption,
    AcpTurnUsage,
  } from "./acp-transport";
  import type { AcpProjectedItem, AcpProjectionState } from "./acp-projection";
  import { basename, cost, duration, tokens } from "./format";
  import { hub, type Machine } from "./hub.svelte";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import ComposerCard from "./ui/ComposerCard.svelte";
  import Dot from "./ui/Dot.svelte";
  import Icon from "./ui/Icon.svelte";
  import * as InputGroup from "./ui/input-group";
  import * as Message from "./ui/message";
  import Picker, { type ChoiceGroup } from "./ui/Picker.svelte";
  import Reasoning from "./ui/ai/Reasoning.svelte";
  import { Skeleton } from "./ui/skeleton";
  import { Spinner } from "./ui/spinner";
  import { codeBlock, composerText, composerTools, type Variant } from "./ui/styles";
  import Tag from "./ui/Tag.svelte";
  import * as Trace from "./ui/trace";

  export interface AcpThreadFixture {
    agent: AcpAgentInfo;
    title?: string;
    cwd?: string;
    activeTurn?: boolean;
    turnUsage?: AcpTurnUsage;
    projection: AcpProjectionState;
    figures?: Record<string, AcpFigureState>;
    error?: string;
    onrespond?: (requestId: string, optionId: string) => void;
    onsend?: (text: string) => void;
    oncancel?: () => void;
    onconfig?: (configId: string, value: string) => void;
    onmode?: (modeId: string) => void;
  }

  let {
    machine,
    agentId,
    sessionId,
    sidebar,
    onsidebar,
    fixture,
  }: {
    machine: Machine;
    agentId: string;
    sessionId: string;
    sidebar: boolean;
    onsidebar: () => void;
    fixture?: AcpThreadFixture;
  } = $props();

  const machineState = $derived(fixture ? undefined : acp.forMachine(machine.id));
  const agent = $derived(fixture?.agent ?? machineState?.agent(agentId));
  const agentKind = $derived<"agy" | "acp">(agent?.kind ?? (agentId === "agy" ? "agy" : "acp"));
  const agentLabel = $derived(agent?.label ?? agentId);
  const liveSession = $derived<AcpSessionState | undefined>(
    machineState ? machineState.getOrCreateSession(agentId, sessionId) : undefined,
  );

  const projection = $derived<AcpProjectionState>(
    fixture?.projection ??
      liveSession?.projection ?? {
        items: [],
        configOptions: [],
        availableCommands: [],
        pendingPermissions: [],
        seq: 0,
      },
  );
  const activeTurn = $derived(fixture ? !!fixture.activeTurn : !!liveSession?.activeTurn);
  const cwd = $derived(fixture?.cwd ?? liveSession?.cwd ?? agent?.defaultCwd ?? "");
  const title = $derived(
    fixture?.title ??
      liveSession?.title ??
      projection.title ??
      (cwd ? basename(cwd) : undefined) ??
      sessionId,
  );
  const turnUsage = $derived(fixture?.turnUsage ?? liveSession?.turnUsage);
  const sessionError = $derived(fixture?.error ?? liveSession?.error);
  const supportsImage = $derived(!!agent?.agentCapabilities?.promptCapabilities?.image);
  const connected = $derived(fixture ? true : machineState?.connection === "open");

  let scroller = $state<HTMLElement>();
  let pinnedBottom = $state(true);
  let draftText = $state("");
  let draftImages = $state<AcpDraftImage[]>([]);
  let composerError = $state<string>();
  let fileInput = $state<HTMLInputElement>();
  let field = $state<ReturnType<typeof DraftField>>();
  let permissionBusy = $state<Record<string, boolean>>({});
  let permissionError = $state<string>();
  let expandedCode = $state<Record<string, boolean>>({});
  let expandedOutput = $state<Record<string, boolean>>({});
  const touch = typeof matchMedia === "function" ? matchMedia("(pointer: coarse)").matches : false;

  // Sync draft with liveSession when switching ACP sessions.
  $effect(() => {
    const current = liveSession;
    if (!current) return;
    draftText = untrack(() => current.draftText);
    draftImages = untrack(() => [...current.draftImages]);
  });

  // Attach to bridge session when mounted or when connection becomes open.
  $effect(() => {
    if (fixture) return;
    const state = machineState;
    const aId = agentId;
    const sId = sessionId;
    if (!state || state.connection !== "open") return;
    void untrack(() => state.attachSession(aId, sId));
    return () => {
      state.detachSession(aId, sId);
    };
  });

  // Mark ACP session as read while focused.
  $effect(() => {
    if (fixture) return;
    const mId = machine.id;
    const aId = agentId;
    const sId = sessionId;
    const row = machineState?.rows.find((r) => r.agentId === aId && r.sessionId === sId);
    if (row) void hub.markRead(mId, acpThreadStateId(aId, sId), row.thread, true);
  });

  onDestroy(() => {
    if (liveSession) {
      liveSession.draftText = draftText;
      liveSession.draftImages = draftImages;
    }
  });

  // Trigger figure fetches for any figure IDs referenced in projected assistant messages.
  $effect(() => {
    if (fixture || !machineState || machineState.connection !== "open") return;
    for (const item of projection.items) {
      if (item.kind !== "assistant") continue;
      for (const seg of item.segments) {
        if (seg.kind === "figure" && seg.id) {
          machineState.loadFigure(seg.id);
        }
      }
    }
  });

  // Keep transcript scrolled to bottom when pinned and new content streams in.
  $effect(() => {
    void projection.items;
    void projection.pendingPermissions.length;
    if (!pinnedBottom || !scroller) return;
    void tick().then(() => {
      if (scroller && pinnedBottom) {
        scroller.scrollTop = scroller.scrollHeight;
      }
    });
  });

  function onscroll() {
    if (!scroller) return;
    const distance = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight;
    pinnedBottom = distance < 64;
  }

  function figureState(id: string): AcpFigureState | undefined {
    if (fixture?.figures) return fixture.figures[id];
    return machineState?.figures.get(id);
  }

  function configOptionGroups(option: AcpConfigOption): ChoiceGroup[] {
    const raw = option.options ?? [];
    if (!raw.length) return [{ choices: [] }];
    const grouped: ChoiceGroup[] = [];
    const flatChoices: ChoiceGroup["choices"] = [];
    for (const item of raw) {
      if ("options" in item && Array.isArray(item.options)) {
        grouped.push({
          label: item.name,
          choices: item.options.map((choice) => ({
            value: choice.value,
            label: choice.name,
            detail: choice.description,
          })),
        });
      } else if ("value" in item) {
        flatChoices.push({
          value: item.value,
          label: item.name,
          detail: item.description,
        });
      }
    }
    if (flatChoices.length) grouped.unshift({ choices: flatChoices });
    return grouped;
  }

  const usageSummary = $derived.by(() => {
    if (!turnUsage) return undefined;
    const parts: string[] = [];
    if (typeof turnUsage.inputTokens === "number")
      parts.push(`${tokens(turnUsage.inputTokens)} in`);
    if (typeof turnUsage.outputTokens === "number")
      parts.push(`${tokens(turnUsage.outputTokens)} out`);
    if (typeof turnUsage.costUsd === "number" && turnUsage.costUsd > 0)
      parts.push(cost(turnUsage.costUsd));
    if (typeof turnUsage.durationMs === "number" && turnUsage.durationMs > 0)
      parts.push(duration(turnUsage.durationMs));
    return parts.length ? parts.join(" · ") : undefined;
  });

  function permissionVariant(kind: AcpPermissionOption["kind"]): Variant {
    switch (kind) {
      case "allow_once":
        return "warning";
      case "allow_always":
        return "danger";
      case "reject_once":
      case "reject_always":
        return "safe";
      default:
        return "default";
    }
  }

  function formatPermissionPreview(permission: AcpPendingPermission): {
    code?: string;
    lang?: string;
  } {
    const input = permission.params.toolCall?.rawInput;
    if (!input) return {};
    if (typeof input === "string") return { code: input, lang: "text" };
    if (typeof input === "object" && !Array.isArray(input)) {
      const rec = input as Record<string, unknown>;
      if (typeof rec.code === "string") return { code: rec.code, lang: "js" };
      if (typeof rec.command === "string") return { code: rec.command, lang: "bash" };
    }
    try {
      return { code: JSON.stringify(input, null, 2), lang: "json" };
    } catch {
      return {};
    }
  }

  async function handlePermission(permission: AcpPendingPermission, option: AcpPermissionOption) {
    if (permissionBusy[permission.requestId]) return;
    permissionError = undefined;
    if (fixture?.onrespond) {
      fixture.onrespond(permission.requestId, option.optionId);
      return;
    }
    if (!machineState) return;
    permissionBusy = { ...permissionBusy, [permission.requestId]: true };
    const err = await machineState.respondPermission(
      agentId,
      sessionId,
      permission.requestId,
      option.optionId,
    );
    const next = { ...permissionBusy };
    delete next[permission.requestId];
    permissionBusy = next;
    if (err) permissionError = err;
  }

  async function addFiles(files: FileList | File[]) {
    if (!supportsImage) return;
    composerError = undefined;
    const next = [...draftImages];
    for (const file of Array.from(files)) {
      try {
        next.push(await readImageFileAsAcpDraft(file));
      } catch (err) {
        composerError = err instanceof Error ? err.message : "Could not attach image.";
      }
    }
    draftImages = next;
  }

  function removeImage(id: string) {
    draftImages = draftImages.filter((img) => img.id !== id);
  }

  async function send() {
    const text = draftText.trim();
    if (!text && !draftImages.length) return;
    if (!connected || activeTurn) return;
    composerError = undefined;
    const imagesToSend = [...draftImages];
    draftText = "";
    draftImages = [];
    if (liveSession) {
      liveSession.draftText = "";
      liveSession.draftImages = [];
    }
    pinnedBottom = true;
    if (fixture?.onsend) {
      fixture.onsend(text);
      return;
    }
    await machineState?.sendPrompt(agentId, sessionId, text, imagesToSend);
  }

  async function cancel() {
    if (fixture?.oncancel) {
      fixture.oncancel();
      return;
    }
    await machineState?.cancelTurn(agentId, sessionId);
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.isComposing || event.keyCode === 229) return;
    if (event.key === "Enter" && !event.shiftKey && !touch) {
      event.preventDefault();
      void send();
    }
  }

  function lineCount(text: string): string {
    const count = text.split("\n").length;
    return `${count} ${count === 1 ? "line" : "lines"}`;
  }

  function formatRawJson(value: unknown): string {
    if (typeof value === "string") return value;
    try {
      return JSON.stringify(value, null, 2);
    } catch {
      return String(value);
    }
  }

  function toolStatusTone(status: Extract<AcpProjectedItem, { kind: "tool_call" }>["status"]) {
    if (status === "failed") return "negative" as const;
    if (status === "completed") return "live" as const;
    return "neutral" as const;
  }

  const toggleBtn =
    "-my-1.5 inline-flex min-h-8 items-center gap-1 rounded-control px-2 font-sans text-small text-muted hover:bg-active hover:text-ink max-sm:min-h-11";
  const canSend = $derived(
    connected && !activeTurn && (!!draftText.trim() || !!draftImages.length),
  );
  const currentPermission = $derived(projection.pendingPermissions[0]);
</script>

<div class="flex min-h-0 flex-1 flex-col bg-surface" data-acp-thread>
  <!-- Single session header matching ThreadView.svelte -->
  <header
    class="@container/chrome flex h-bar flex-none items-center gap-2 border-b border-rule px-4 pt-safe max-sm:gap-0 max-sm:px-1 touch:[&_button]:min-h-11 touch:[&_button]:min-w-11"
  >
    {#if !sidebar}
      <Button variant="quiet" icon="sidebar" label="Show sidebar" onclick={onsidebar} />
    {/if}
    <div class="flex min-w-0 flex-1 items-center gap-2 max-sm:gap-0">
      <div class="min-w-0 max-w-[38%] shrink-0 max-sm:max-w-none max-sm:flex-1">
        <MachineTarget {machine} threadTitle={title} />
      </div>
      <span class="text-muted max-sm:hidden" aria-hidden="true">/</span>
      <span class="inline-flex shrink-0 items-center text-muted max-sm:hidden" title={agentLabel}>
        <AgyMark size={15} kind={agentKind} />
      </span>
      <SessionTitle {title}>
        {#snippet children()}
          <div class="grid gap-3 p-4 text-small">
            <div class="flex items-center gap-2">
              <AgyMark size={16} kind={agentKind} class="text-ink" />
              <span class="font-semibold text-ink">{agentLabel}</span>
              {#if agent?.agentInfo?.version}
                <Tag mono>{agent.agentInfo.version}</Tag>
              {/if}
            </div>
            <dl class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-small">
              <dt class="text-muted">Session</dt>
              <dd class="truncate font-mono text-ink" title={sessionId}>{sessionId}</dd>
              {#if cwd}
                <dt class="text-muted">Workspace</dt>
                <dd class="min-w-0 truncate font-mono text-ink" title={cwd}>
                  <Path path={cwd} />
                </dd>
              {/if}
              {#if projection.modes?.currentModeId}
                <dt class="text-muted">Mode</dt>
                <dd class="truncate text-ink">{projection.modes.currentModeId}</dd>
              {/if}
              {#if turnUsage}
                {#if typeof turnUsage.inputTokens === "number"}
                  <dt class="text-muted">Input tokens</dt>
                  <dd class="font-mono tabular-nums text-ink">
                    {turnUsage.inputTokens.toLocaleString()}
                  </dd>
                {/if}
                {#if typeof turnUsage.outputTokens === "number"}
                  <dt class="text-muted">Output tokens</dt>
                  <dd class="font-mono tabular-nums text-ink">
                    {turnUsage.outputTokens.toLocaleString()}
                  </dd>
                {/if}
                {#if typeof turnUsage.cachedInputTokens === "number" && turnUsage.cachedInputTokens > 0}
                  <dt class="text-muted">Cached</dt>
                  <dd class="font-mono tabular-nums text-ink">
                    {turnUsage.cachedInputTokens.toLocaleString()}
                  </dd>
                {/if}
                {#if typeof turnUsage.costUsd === "number"}
                  <dt class="text-muted">Turn cost</dt>
                  <dd class="font-mono tabular-nums text-ink">{cost(turnUsage.costUsd)}</dd>
                {/if}
              {/if}
            </dl>
          </div>
        {/snippet}
      </SessionTitle>
    </div>

    <div class="flex flex-none items-center gap-1.5 text-muted">
      {#if usageSummary}
        <span
          class="hidden font-mono text-tiny tabular-nums text-muted @min-[760px]/chrome:inline"
          title="Last turn usage"
        >
          {usageSummary}
        </span>
      {/if}
      {#each projection.configOptions as option (option.id)}
        {#if option.options?.length}
          <Picker
            class="max-w-44 shrink"
            label={option.name}
            title={option.description || option.name}
            value={option.currentValue}
            groups={configOptionGroups(option)}
            disabled={!connected || activeTurn}
            confirmed
            onchange={(value) => {
              if (fixture?.onconfig) fixture.onconfig(option.id, value);
              else void machineState?.setConfigOption(agentId, sessionId, option.id, value);
            }}
          />
        {/if}
      {/each}
      {#if !projection.configOptions.some((o) => o.category === "mode") && projection.modes?.availableModes?.length}
        <Picker
          class="max-w-36 shrink"
          label="Mode"
          title="Session mode"
          value={projection.modes.currentModeId ?? ""}
          groups={[
            {
              choices: projection.modes.availableModes.map((mode) => ({
                value: mode.id,
                label: mode.name,
                detail: mode.description,
              })),
            },
          ]}
          disabled={!connected || activeTurn}
          confirmed
          onchange={(modeId) => {
            if (fixture?.onmode) fixture.onmode(modeId);
            else void machineState?.setMode(agentId, sessionId, modeId);
          }}
        />
      {/if}
    </div>
  </header>

  <!-- Centered flat reading surface -->
  <div
    bind:this={scroller}
    {onscroll}
    class="min-h-0 flex-1 overflow-y-auto overscroll-contain"
    role="log"
    aria-label="Conversation"
  >
    <div class="mx-auto flex w-full max-w-column flex-col gap-3 px-6 pt-5 pb-8 max-sm:px-4">
      {#if !projection.items.length && !activeTurn}
        <div class="grid justify-items-center gap-2 py-[14dvh] text-center text-muted">
          <AgyMark size={26} kind={agentKind} />
          <p class="text-body text-muted">Send a message to continue with {agentLabel}.</p>
        </div>
      {/if}

      {#each projection.items as item (item.id)}
        {#if item.kind === "user"}
          <div class="flex justify-end">
            <div class="max-w-[85%] min-w-0">
              {#if item.images?.length}
                <div class="mb-2 flex flex-wrap justify-end gap-2">
                  {#each item.images as img, idx (idx)}
                    <img
                      src={`data:${img.mimeType};base64,${img.data}`}
                      alt={`Attachment ${idx + 1}`}
                      class="max-h-48 max-w-full rounded-card border border-rule object-contain"
                    />
                  {/each}
                </div>
              {/if}
              {#if item.text}
                <PromptBubble entry={{ seq: 0, position: 0, kind: "user", text: item.text }} />
              {/if}
            </div>
          </div>
        {:else if item.kind === "thought"}
          <article class="min-w-0 py-0.5" data-kind="reasoning">
            <Reasoning
              heading={item.streaming ? "Thinking" : "Thought"}
              running={item.streaming}
              defaultOpen={false}
            >
              <Markdown text={item.text} quiet />
            </Reasoning>
          </article>
        {:else if item.kind === "assistant"}
          <article class="group/entry relative min-w-0 py-1.5" data-kind="assistant">
            <Message.Root>
              <Message.Content class="document text-base leading-[1.5625]">
                {#each item.segments as seg, sIdx (sIdx)}
                  {#if seg.kind === "markdown"}
                    <Markdown
                      text={seg.text}
                      streaming={item.streaming}
                      codeHeaders={!activeTurn && !item.streaming}
                    />
                  {:else if seg.raw}
                    <FigureView raw={seg.raw} />
                  {:else if seg.id}
                    {@const fig = figureState(seg.id)}
                    {#if fig?.status === "ready" && fig.raw}
                      <FigureView raw={fig.raw} />
                    {:else if fig?.status === "error"}
                      <figure
                        class="my-2 rounded-card border border-rule bg-raised/40 px-3.5 py-2.5 text-small"
                      >
                        <figcaption class="font-medium text-ink">
                          {seg.label || `Figure ${seg.id}`}
                        </figcaption>
                        <p class="mt-1 text-muted">{fig.error || "Figure unavailable."}</p>
                      </figure>
                    {:else}
                      <Skeleton class="my-2 h-28 w-full rounded-card" />
                    {/if}
                  {/if}
                {/each}
              </Message.Content>
            </Message.Root>
            {#if !item.streaming && item.text.trim()}
              <ResponseCopy text={item.text} />
            {/if}
          </article>
        {:else if item.kind === "tool_call"}
          {@const isRunning = item.status === "pending" || item.status === "in_progress"}
          {@const isFailed = item.status === "failed"}
          {@const codeMode = item.codeMode}
          <article class="min-w-0 py-0.5" data-kind="tool">
            {#if codeMode}
              {@const codeOpen = expandedCode[item.id] ?? isRunning}
              {@const hasOut = !!(codeMode.stdout || codeMode.stderr)}
              {@const outText = [codeMode.stdout, codeMode.stderr].filter(Boolean).join("\n")}
              {@const outOpen =
                expandedOutput[item.id] ?? (hasOut && outText.split("\n").length <= 8)}
              <Trace.Root
                class="grid grid-cols-[max-content_minmax(0,1fr)_auto] gap-x-3 gap-y-0 max-sm:grid-cols-[minmax(0,1fr)_auto]"
              >
                <div class="col-span-full grid grid-cols-subgrid items-start py-[5px]">
                  <Trace.Line
                    status={isFailed ? "error" : isRunning ? "running" : undefined}
                    class="min-h-5 gap-2 text-small font-medium whitespace-nowrap max-sm:col-span-full"
                  >
                    <Trace.Icon class={["size-3.5", isFailed ? "text-negative" : "text-kind-run"]}>
                      {#if isRunning}
                        <Spinner class="size-3.5 text-working-ink" aria-label="Running" />
                      {:else if isFailed}
                        <CircleAlertIcon />
                      {:else}
                        <TerminalIcon />
                      {/if}
                    </Trace.Icon>
                    <Trace.Title class={isFailed ? "text-negative" : "text-muted"}>
                      {codeMode.mode === "wait" ? "Wait" : "Exec"}
                    </Trace.Title>
                  </Trace.Line>

                  <div class="min-w-0 wrap-break-word font-mono text-code text-ink">
                    <span class="truncate">{codeMode.summary}</span>
                    {#if codeMode.box}
                      <Tag mono class="ml-1.5">{codeMode.box}</Tag>
                    {/if}
                    {#if codeMode.workdir}
                      <span class="ml-1.5 font-sans text-small text-muted">
                        in <span class="font-mono"><Path path={codeMode.workdir} /></span>
                      </span>
                    {/if}
                  </div>

                  <span
                    class="flex min-h-5 items-center justify-end gap-2 font-mono text-small whitespace-nowrap tabular-nums"
                  >
                    {#if codeMode.code}
                      <button
                        type="button"
                        class={toggleBtn}
                        aria-expanded={codeOpen}
                        onclick={() => (expandedCode = { ...expandedCode, [item.id]: !codeOpen })}
                      >
                        <span class={codeOpen ? "rotate-0" : "-rotate-90"}>
                          <Icon name="chevron" size={12} />
                        </span>
                        <span
                          >Script <span class="font-normal text-muted"
                            >{lineCount(codeMode.code)}</span
                          ></span
                        >
                      </button>
                    {/if}
                    {#if hasOut}
                      <button
                        type="button"
                        class={toggleBtn}
                        aria-expanded={outOpen}
                        onclick={() =>
                          (expandedOutput = { ...expandedOutput, [item.id]: !outOpen })}
                      >
                        <span class={outOpen ? "rotate-0" : "-rotate-90"}>
                          <Icon name="chevron" size={12} />
                        </span>
                        <span
                          >Output <span class="font-normal text-muted">{lineCount(outText)}</span
                          ></span
                        >
                      </button>
                    {/if}
                    {#if isRunning}
                      <span class="inline-flex items-center gap-1.5 text-working-ink">
                        <Dot tone="running" size={6} />running
                      </span>
                    {:else if codeMode.exitCode != null && codeMode.exitCode !== 0}
                      <Tag tone="negative">exit {codeMode.exitCode}</Tag>
                    {:else if isFailed}
                      <Tag tone="negative">failed</Tag>
                    {/if}
                  </span>

                  {#if codeMode.code && codeOpen}
                    <div class="col-[2/-1] min-w-0 max-sm:col-span-full">
                      <pre class="{codeBlock} mt-1 mb-1.5 max-h-80 px-3 py-2.5 whitespace-pre"><Code
                          code={codeMode.code}
                          lang="js"
                        /></pre>
                    </div>
                  {/if}

                  {#if hasOut && outOpen}
                    <div class="col-[2/-1] min-w-0 max-sm:col-span-full">
                      <pre
                        class={[
                          codeBlock,
                          "mt-1 mb-1.5 max-h-80 px-3 py-2.5 whitespace-pre-wrap wrap-anywhere",
                          isFailed && "border-negative/40 text-negative-ink",
                        ]}><Code code={outText} lang="text" /></pre>
                    </div>
                  {/if}
                </div>
              </Trace.Root>
            {:else}
              {@const inputOpen = expandedCode[item.id] ?? false}
              {@const hasOut = !!item.outputText}
              {@const outOpen = expandedOutput[item.id] ?? false}
              <Trace.Root
                class="grid grid-cols-[max-content_minmax(0,1fr)_auto] gap-x-3 gap-y-0 max-sm:grid-cols-[minmax(0,1fr)_auto]"
              >
                <div class="col-span-full grid grid-cols-subgrid items-start py-[5px]">
                  <Trace.Line
                    status={isFailed ? "error" : isRunning ? "running" : undefined}
                    class="min-h-5 gap-2 text-small font-medium whitespace-nowrap max-sm:col-span-full"
                  >
                    <Trace.Icon
                      class={[
                        "size-3.5",
                        isFailed
                          ? "text-negative"
                          : item.toolKind === "read"
                            ? "text-kind-read"
                            : item.toolKind === "edit"
                              ? "text-kind-write"
                              : item.toolKind === "execute"
                                ? "text-kind-run"
                                : "text-muted",
                      ]}
                    >
                      {#if isRunning}
                        <Spinner class="size-3.5 text-working-ink" aria-label="Running" />
                      {:else if isFailed}
                        <CircleAlertIcon />
                      {:else if item.toolKind === "read"}
                        <FileTextIcon />
                      {:else if item.toolKind === "edit"}
                        <FilePenLineIcon />
                      {:else if item.toolKind === "search"}
                        <SearchIcon />
                      {:else if item.toolKind === "execute"}
                        <TerminalIcon />
                      {:else}
                        <WrenchIcon />
                      {/if}
                    </Trace.Icon>
                    <Trace.Title class={isFailed ? "text-negative" : "text-muted"}>
                      {item.toolKind
                        ? item.toolKind[0].toUpperCase() + item.toolKind.slice(1)
                        : "Tool"}
                    </Trace.Title>
                  </Trace.Line>

                  <div class="min-w-0 wrap-break-word text-body text-ink">
                    <span>{item.title}</span>
                    {#if item.locations.length}
                      <span
                        class="ml-2 inline-flex flex-wrap gap-1.5 font-mono text-code text-muted"
                      >
                        {#each item.locations as loc, lIdx (lIdx)}
                          <span>
                            <Path path={loc.path} />{#if loc.line != null}:{loc.line}{/if}
                          </span>
                        {/each}
                      </span>
                    {/if}
                  </div>

                  <span
                    class="flex min-h-5 items-center justify-end gap-2 font-mono text-small whitespace-nowrap tabular-nums"
                  >
                    {#if item.rawInput !== undefined}
                      <button
                        type="button"
                        class={toggleBtn}
                        aria-expanded={inputOpen}
                        onclick={() => (expandedCode = { ...expandedCode, [item.id]: !inputOpen })}
                      >
                        <span class={inputOpen ? "rotate-0" : "-rotate-90"}>
                          <Icon name="chevron" size={12} />
                        </span>
                        <span>Input</span>
                      </button>
                    {/if}
                    {#if hasOut}
                      <button
                        type="button"
                        class={toggleBtn}
                        aria-expanded={outOpen}
                        onclick={() =>
                          (expandedOutput = { ...expandedOutput, [item.id]: !outOpen })}
                      >
                        <span class={outOpen ? "rotate-0" : "-rotate-90"}>
                          <Icon name="chevron" size={12} />
                        </span>
                        <span>Output</span>
                      </button>
                    {/if}
                    {#if isRunning}
                      <span class="inline-flex items-center gap-1.5 text-working-ink">
                        <Dot tone="running" size={6} />running
                      </span>
                    {:else if isFailed}
                      <Tag tone={toolStatusTone(item.status)}>failed</Tag>
                    {/if}
                  </span>

                  {#if item.rawInput !== undefined && inputOpen}
                    <div class="col-[2/-1] min-w-0 max-sm:col-span-full">
                      <pre
                        class="{codeBlock} mt-1 mb-1.5 max-h-72 px-3 py-2.5 whitespace-pre-wrap wrap-anywhere"><Code
                          code={formatRawJson(item.rawInput)}
                          lang="json"
                        /></pre>
                    </div>
                  {/if}

                  {#if hasOut && outOpen}
                    <div class="col-[2/-1] min-w-0 max-sm:col-span-full">
                      <pre
                        class="{codeBlock} mt-1 mb-1.5 max-h-72 px-3 py-2.5 whitespace-pre-wrap wrap-anywhere"><Code
                          code={item.outputText ?? ""}
                          lang="text"
                        /></pre>
                    </div>
                  {/if}
                </div>
              </Trace.Root>
            {/if}

            {#if item.diffs.length}
              <div class="mt-1 grid gap-2">
                {#each item.diffs as diff, dIdx (dIdx)}
                  <div class="min-w-0">
                    <div class="mb-1 flex items-center gap-1.5 font-mono text-small text-muted">
                      <FilePenLineIcon class="size-3.5 shrink-0 text-kind-write" />
                      <Path path={diff.path} />
                    </div>
                    <DiffView
                      file={{
                        Path: diff.path,
                        BeforePath: diff.beforePath,
                        AfterPath: diff.afterPath,
                        Diff: diff.diff,
                      }}
                      workspace={cwd}
                    />
                  </div>
                {/each}
              </div>
            {/if}
          </article>
        {:else if item.kind === "plan"}
          <section
            aria-label="Plan"
            class="my-1 rounded-card border border-rule bg-raised/45 px-3.5 py-2.5"
          >
            <h2 class="mb-2 text-small font-medium text-muted">Plan</h2>
            <ul class="grid gap-1.5">
              {#each item.entries as entry, eIdx (eIdx)}
                <li class="flex items-start gap-2 text-small leading-5">
                  <span class="mt-0.5 flex size-4 shrink-0 items-center justify-center">
                    {#if entry.status === "completed"}
                      <CheckIcon class="size-3.5 text-positive" />
                    {:else if entry.status === "in_progress"}
                      <Spinner class="size-3.5 text-working-ink" aria-label="In progress" />
                    {:else}
                      <CircleIcon class="size-3 text-muted" />
                    {/if}
                  </span>
                  <span
                    class={[
                      "min-w-0 flex-1",
                      entry.status === "completed" ? "text-muted line-through" : "text-ink",
                    ]}>{entry.content}</span
                  >
                  {#if entry.priority}
                    <Tag>{entry.priority}</Tag>
                  {/if}
                </li>
              {/each}
            </ul>
          </section>
        {/if}
      {/each}

      {#if activeTurn}
        <div class="flex items-center gap-2 py-1 text-small text-muted" role="status">
          <Spinner class="size-3.5 text-working-ink" />
          <span>Working</span>
        </div>
      {/if}
    </div>
  </div>

  <!-- Floating composer & pending permission approval bar -->
  <div class="flex-none bg-surface px-6 pt-1 pb-4 pb-safe max-sm:px-4">
    <div class="mx-auto w-full max-w-column">
      {#if currentPermission}
        {@const preview = formatPermissionPreview(currentPermission)}
        <article
          class="mb-3 min-w-0 rounded-card border border-rule bg-raised/60 p-3.5 text-body wrap-anywhere"
          data-prompt
        >
          <div class="flex items-baseline gap-3">
            <h2 class="font-semibold text-ink">
              {currentPermission.params.toolCall?.title || "Permission required"}
            </h2>
            {#if currentPermission.params.toolCall?.kind}
              <Tag>{currentPermission.params.toolCall.kind}</Tag>
            {/if}
            {#if projection.pendingPermissions.length > 1}
              <span class="ml-auto whitespace-nowrap text-small text-muted tabular-nums">
                1 of {projection.pendingPermissions.length}
              </span>
            {/if}
          </div>
          {#if preview.code}
            <pre class="{codeBlock} my-2.5 max-h-60 p-2.5 whitespace-pre-wrap wrap-anywhere"><code
                ><Code code={preview.code} lang={preview.lang} /></code
              ></pre>
          {/if}
          <div class="mt-3 flex flex-wrap gap-2">
            {#each currentPermission.params.options as option (option.optionId)}
              <Button
                variant={permissionVariant(option.kind)}
                size="lg"
                disabled={!!permissionBusy[currentPermission.requestId]}
                onclick={() => void handlePermission(currentPermission, option)}
              >
                {option.name}
              </Button>
            {/each}
          </div>
          {#if permissionError}
            <Alert class="mt-2">{permissionError}</Alert>
          {/if}
        </article>
      {/if}

      <ComposerCard
        accepts={supportsImage && connected && !activeTurn}
        onfiles={(files) => void addFiles(files)}
        onsubmit={() => void send()}
      >
        {#if draftImages.length}
          <div class="flex flex-wrap gap-2 px-3.5 pt-3">
            {#each draftImages as img (img.id)}
              <div
                class="group relative overflow-hidden rounded-control border border-rule bg-raised"
              >
                <img src={img.previewUrl} alt={img.name} class="size-14 object-cover" />
                <button
                  type="button"
                  class="absolute top-0.5 right-0.5 flex size-5 items-center justify-center rounded-full bg-popover/90 text-ink shadow-xs hover:bg-active"
                  aria-label={`Remove ${img.name}`}
                  onclick={() => removeImage(img.id)}
                >
                  <Icon name="close" size={12} />
                </button>
              </div>
            {/each}
          </div>
        {/if}

        <div class="relative min-w-0">
          <DraftField
            id="composer-text"
            bind:this={field}
            label={`Message ${agentLabel}`}
            class={[composerText, "min-h-[3.25rem] pt-3 pb-1 text-base"]}
            bind:value={draftText}
            items={[]}
            {onkeydown}
            onpaste={(event) => {
              if (!supportsImage || !connected || activeTurn) return;
              const files = Array.from(event.clipboardData?.files ?? []).filter((f) =>
                f.type.startsWith("image/"),
              );
              if (!files.length) return;
              if (!event.clipboardData?.types.includes("text/plain")) event.preventDefault();
              void addFiles(files);
            }}
            disabled={!connected}
            placeholder={`Message ${agentLabel}…`}
          />
        </div>

        <InputGroup.Addon
          align="block-end"
          class="{composerTools} cursor-default flex-wrap gap-1 text-body font-normal select-auto"
        >
          {#if supportsImage}
            <input
              bind:this={fileInput}
              type="file"
              accept="image/*"
              multiple
              class="sr-only"
              onchange={(event) => {
                if (event.currentTarget.files?.length) {
                  void addFiles(event.currentTarget.files);
                  event.currentTarget.value = "";
                }
              }}
            />
            <Button
              variant="quiet"
              icon="attach"
              label="Attach image"
              tooltip
              disabled={!connected || activeTurn}
              onclick={() => fileInput?.click()}
            />
          {/if}

          <span class="min-w-0 flex-1 truncate px-1 text-small text-muted">
            {#if cwd}
              <Path path={basename(cwd)} title={cwd} />
            {/if}
          </span>

          {#if activeTurn}
            <Button
              variant="quiet-danger"
              shape="round"
              icon="stop"
              label="Stop turn"
              tooltip
              size="lg"
              onclick={() => void cancel()}
            />
          {/if}
          <Button
            type="submit"
            variant="primary"
            shape="round"
            icon="send"
            label="Send message"
            size="lg"
            disabled={!canSend}
          />
        </InputGroup.Addon>
      </ComposerCard>

      {#if sessionError || composerError}
        <div class="pt-2">
          <Alert>{composerError ?? sessionError}</Alert>
        </div>
      {/if}
    </div>
  </div>
</div>
