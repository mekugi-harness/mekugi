<script lang="ts">
  import type { AcpStreamAdapter } from "./acp-stream.svelte";
  import type {
    Model,
    ModelListResponse,
    PermissionProfileListResponse,
    ReasoningEffort,
    ThreadSettingsUpdateParams,
  } from "./protocol";
  import { GEMINI_WEB } from "./protocol";
  import { semantic } from "./semantic.svelte";
  import { streams } from "./stream.svelte";
  import { errorText } from "./transport";
  import ModelControl from "./ModelControl.svelte";
  import PermissionControls from "./PermissionControls.svelte";
  import Picker from "./ui/Picker.svelte";

  let {
    disabled = false,
    shellTarget,
    acpStream,
    onerror,
    onmodels,
  }: {
    disabled?: boolean;
    shellTarget?: string;
    acpStream?: AcpStreamAdapter;
    onerror: (message?: string) => void;
    onmodels?: (models: Model[], loaded: boolean, accountId?: string) => void;
  } = $props();
  let available = $state(0);
  const stream = $derived(streams.current);
  let busy = $state(false);
  let threadModels = $state.raw<Model[]>([]);
  let modelsLoaded = $state(false);
  let geminiAccountId = $state<string>();
  let catalogRevision = $state(0);
  const isGemini = $derived(stream.session?.modelProvider === GEMINI_WEB);
  let profiles = $state.raw<PermissionProfileListResponse["data"]>([]);
  let updateError = $state<string>();
  let profileError = $state<string>();
  let loadedKey: string | undefined;
  const catalogThread = $derived(stream.session?.thread);
  const catalogWorkspace = $derived(stream.session?.workspace);
  // Thread-scoped catalogs need a loaded thread. Wait for this connection's
  // resume; a concurrent request can run before it and fail with "thread not found".
  const catalogAttached = $derived(stream.attached);

  $effect(() => {
    if (acpStream) return;
    const target = stream.machine;
    const threadId = catalogThread;
    if (!target || target.connection !== "open" || !threadId || !catalogAttached) return;
    if (isGemini) void catalogRevision;
    const key = `${target.id}:${threadId}`;
    void catalogWorkspace;
    if (loadedKey !== key) {
      loadedKey = key;
      threadModels = [];
      geminiAccountId = undefined;
      modelsLoaded = false;
      profiles = [];
      updateError = undefined;
    }
    profileError = undefined;
    const request = new AbortController();
    const { signal } = request;
    void target
      .request<ModelListResponse>("model/list", { includeHidden: false, threadId }, { signal })
      .then((res) => {
        if (!signal.aborted) {
          threadModels = res.data ?? [];
          geminiAccountId = res.gemini?.selectedId ?? undefined;
          modelsLoaded = true;
        }
      })
      .catch((err) => {
        if (!signal.aborted && isGemini) profileError = errorText(err);
      });
    if (isGemini) return () => request.abort();
    void target
      .request<PermissionProfileListResponse>("permissionProfile/list", { threadId }, { signal })
      .then((res) => {
        if (!signal.aborted) profiles = res.data;
      })
      .catch((err) => {
        if (!signal.aborted) profileError = `Could not list permissions: ${errorText(err)}`;
      });
    return () => request.abort();
  });

  const session = $derived(acpStream ? acpStream.session : stream.session);
  const acpCatalog = $derived(acpStream?.catalog);
  const acpModeLabel = $derived(
    acpCatalog?.modes.find((m) => m.id === acpCatalog.currentMode)?.name ??
      acpCatalog?.currentMode ??
      "",
  );
  const currentModel = $derived(session?.model ?? "");
  // The machine catalog can name a mode, but only the thread catalog
  // determines which models this account can select.
  const pendingLabel = $derived.by(() => {
    if (!isGemini || modelsLoaded || profileError) return undefined;
    const cached = stream.machine?.gemini?.catalog?.data.find(
      (item) => item.id === currentModel || item.model === currentModel,
    );
    return cached?.displayName || "Gemini";
  });
  const currentEffort = $derived(session?.effort ?? "");
  const currentTier = $derived(session?.serviceTier ?? "");
  const currentProfile = $derived(session?.permissionProfile ?? "");
  const currentApprovalPolicy = $derived(session?.approvalPolicy ?? null);
  const currentApprovalsReviewer = $derived(session?.approvalsReviewer ?? null);
  const baseProfileLabel = $derived(profiles.find((p) => p.id === currentProfile)?.label);
  const approvalSummaryLabel = $derived.by(() => {
    if (!currentApprovalPolicy) return undefined;
    if (currentApprovalPolicy === "never") return "No approvals";
    if (currentApprovalPolicy === "on-request") {
      return currentApprovalsReviewer === "auto_review" ||
        currentApprovalsReviewer === "guardian_subagent"
        ? "Auto review"
        : "On request";
    }
    if (currentApprovalPolicy === "untrusted") return "Untrusted";
    return currentApprovalPolicy;
  });
  const profileLabel = $derived(
    currentProfile === ":danger-full-access" && currentApprovalPolicy === "never"
      ? "YOLO"
      : [baseProfileLabel, approvalSummaryLabel].filter(Boolean).join(" · ") || undefined,
  );
  const guard = $derived(session?.remoteWriteGuard);
  const hasPermissions = $derived(
    isGemini
      ? guard != null
      : profiles.length > 0 || currentApprovalPolicy != null || guard != null,
  );
  $effect(() => onerror(session ? (updateError ?? profileError) : undefined));
  $effect(() => onmodels?.(threadModels, modelsLoaded, geminiAccountId));
  const selectedModel = $derived(
    threadModels.find((m) => m.id === currentModel || m.model === currentModel),
  );
  const fast = $derived(currentTier === "fast" || currentTier === "priority");
  const fastTier = $derived(
    selectedModel?.serviceTiers?.find((tier) => tier.id === "priority" || tier.id === "fast")?.id,
  );

  async function update(patch: Omit<ThreadSettingsUpdateParams, "threadId">) {
    if (busy || disabled) return;
    const key = loadedKey;
    busy = true;
    updateError = undefined;
    try {
      const result = await semantic.updateSettings(patch);
      if (loadedKey === key) updateError = result;
    } finally {
      busy = false;
    }
  }

  async function updateAcp(fn: () => Promise<void>) {
    if (busy || disabled) return;
    busy = true;
    updateError = undefined;
    try {
      await fn();
    } catch (err) {
      updateError = errorText(err);
    } finally {
      busy = false;
    }
  }
</script>

{#snippet acpModes()}
  {#if acpStream && acpCatalog?.modes.length}
    <Picker
      label="Mode"
      class="max-w-36"
      confirmed
      value={acpCatalog.currentMode}
      text={acpModeLabel || "Mode"}
      groups={[
        {
          choices: acpCatalog.modes.map((m) => ({
            value: m.id,
            label: m.name,
            detail: m.description,
          })),
        },
      ]}
      disabled={disabled || busy}
      onchange={(mode) => void updateAcp(() => acpStream.setMode(mode))}
    />
  {/if}
{/snippet}

{#snippet permissions(compact = false)}
  <PermissionControls
    profiles={isGemini ? [] : profiles}
    profile={isGemini ? "" : currentProfile}
    approvalPolicy={isGemini ? null : currentApprovalPolicy}
    approvalsReviewer={isGemini ? null : currentApprovalsReviewer}
    {guard}
    {compact}
    disabled={disabled || busy}
    onchange={update}
  />
{/snippet}

<!-- Use the space left by the actual tools and send controls, not the viewport.
     The same desktop can be a wide chat or a narrow split with Changes open. -->
<div bind:clientWidth={available} class="flex min-w-0 flex-1 items-center justify-end gap-0.5">
  {#if shellTarget}
    <span class="truncate px-1 text-small text-muted" title={shellTarget}>
      <span class:sr-only={available < 220}>Shell on{" "}</span><span class="font-medium text-ink"
        >{shellTarget}</span
      >
    </span>
  {:else if acpStream && acpCatalog}
    <ModelControl
      activeProvider={acpStream.agentId}
      providerKind={acpStream.agentKind}
      models={acpCatalog.models}
      model={acpCatalog.currentModel}
      effort={acpCatalog.currentEffort}
      profile={acpModeLabel || undefined}
      compact={available < 88}
      showEffort={available >= 170}
      disabled={disabled || busy}
      onmodel={(model) => void updateAcp(() => acpStream.setModel(model))}
      oneffort={(effort) => void updateAcp(() => acpStream.setEffort(effort))}
      extra={acpCatalog.modes.length ? acpModes : undefined}
    />
  {:else if session}
    {#if pendingLabel || threadModels.some((item) => !item.hidden)}
      <ModelControl
        providerKind={isGemini ? "gemini" : "mekugi"}
        onopen={() => {
          if (isGemini) catalogRevision++;
        }}
        models={threadModels.filter((item) => !item.hidden)}
        model={currentModel}
        {pendingLabel}
        effort={currentEffort}
        {fast}
        profile={isGemini ? undefined : profileLabel}
        compact={available < 88}
        showEffort={available >= 170}
        disabled={disabled || busy}
        onmodel={(model) => void update({ model })}
        oneffort={(effort) => void update({ effort: effort as ReasoningEffort })}
        onfast={!isGemini && fastTier
          ? () => void update({ serviceTier: fast ? "default" : fastTier })
          : undefined}
        extra={hasPermissions ? permissions : undefined}
      />
    {:else}
      {#if currentModel && !isGemini}
        <span class="min-w-0 max-w-36 truncate px-1.5 text-small text-muted">{currentModel}</span>
      {/if}
      {#if hasPermissions}{@render permissions(available < 360)}{/if}
    {/if}
  {/if}
</div>
