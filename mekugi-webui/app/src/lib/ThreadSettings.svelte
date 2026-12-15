<script lang="ts">
  import type {
    Model,
    ModelListResponse,
    PermissionProfileListResponse,
    ReasoningEffort,
    ThreadSettingsUpdateParams,
  } from "./protocol";
  import { semantic } from "./semantic.svelte";
  import { streams } from "./stream.svelte";
  import { errorText } from "./transport";
  import Icon from "./ui/Icon.svelte";
  import Picker from "./ui/Picker.svelte";
  import * as Popover from "./ui/popover";
  import { settingToggle } from "./ui/select/styles";

  let {
    disabled = false,
    shellTarget,
    onerror,
  }: { disabled?: boolean; shellTarget?: string; onerror: (message?: string) => void } = $props();
  let available = $state(0);
  const stream = $derived(streams.current);
  let busy = $state(false);
  let threadModels = $state.raw<Model[]>([]);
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
    const target = stream.machine;
    const threadId = catalogThread;
    if (!target || target.connection !== "open" || !threadId || !catalogAttached) return;
    const key = `${target.id}:${threadId}`;
    void catalogWorkspace;
    if (loadedKey !== key) {
      loadedKey = key;
      threadModels = [];
      profiles = [];
      updateError = undefined;
    }
    profileError = undefined;
    const request = new AbortController();
    const { signal } = request;
    void target
      .request<ModelListResponse>("model/list", { includeHidden: false, threadId }, { signal })
      .then((res) => {
        if (!signal.aborted) threadModels = res.data ?? [];
      })
      .catch(() => {
        // Keep results for this thread if a refresh fails.
      });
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

  const session = $derived(stream.session);
  const currentModel = $derived(session?.model ?? "");
  const currentEffort = $derived(session?.effort ?? "");
  const currentTier = $derived(session?.serviceTier ?? "");
  const currentProfile = $derived(session?.permissionProfile ?? "");
  $effect(() => onerror(session ? (updateError ?? profileError) : undefined));
  const selectedModel = $derived(
    threadModels.find((m) => m.id === currentModel || m.model === currentModel),
  );
  const efforts = $derived(
    selectedModel?.supportedReasoningEfforts?.map((e) => e.reasoningEffort) ?? [],
  );
  const modelName = $derived(selectedModel?.displayName || currentModel || "Model");
  const effort = $derived(currentEffort || selectedModel?.defaultReasoningEffort || "Effort");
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
</script>

{#snippet permissions()}
  <Picker
    label="Permissions"
    class="max-w-36"
    confirmed
    value={currentProfile}
    text={currentProfile || "Permissions"}
    groups={[
      {
        choices: profiles.map((profile) => ({
          value: profile.id,
          label: profile.id,
          detail: profile.description ?? undefined,
          disabled: !profile.allowed,
        })),
      },
    ]}
    disabled={disabled || busy}
    onchange={(permissions) => void update({ permissions })}
  />
{/snippet}

{#snippet model(inPanel: boolean)}
  {#if threadModels.length}
    {#if inPanel}<span>Model</span>{/if}
    <Picker
      label="Model"
      class="max-w-36"
      confirmed
      value={currentModel}
      text={modelName}
      groups={[
        {
          choices: threadModels
            .filter((m) => !m.hidden)
            .map((m) => ({ value: m.id || m.model, label: m.displayName || m.model || m.id })),
        },
      ]}
      disabled={disabled || busy}
      onchange={(value) => void update({ model: value })}
    />
  {:else if currentModel}
    {#if inPanel}<span>Model</span>{/if}
    <span class="min-w-0 max-w-36 truncate px-1.5 text-small text-muted">{currentModel}</span>
  {/if}
{/snippet}

{#snippet settings()}
  {@render model(true)}
  {#if efforts.length}
    <span>Effort</span>
    <Picker
      label="Reasoning effort"
      class="flex-none"
      confirmed
      value={currentEffort}
      text={effort}
      groups={[
        {
          choices: efforts.map((value) => ({ value, label: value })),
        },
      ]}
      disabled={disabled || busy}
      onchange={(value) => void update({ effort: value as ReasoningEffort })}
    />
  {/if}
  {#if profiles.length}
    <span>Permissions</span>
    {@render permissions()}
  {/if}
  {#if fastTier}
    <span>Service tier</span>
    <button
      type="button"
      class={settingToggle}
      aria-pressed={fast}
      disabled={disabled || busy}
      onclick={() => void update({ serviceTier: fast ? "default" : fastTier })}
    >
      Fast
    </button>
  {/if}
{/snippet}

<!-- Use the space left by the actual tools and send controls, not the viewport.
     The same desktop can be a wide chat or a narrow split with Changes open. -->
<div bind:clientWidth={available} class="flex min-w-0 flex-1 items-center justify-end gap-0.5">
  {#if shellTarget}
    <span class="truncate px-1 text-small text-muted" title={shellTarget}>
      <span class:sr-only={available < 220}>Shell on </span><span class="font-medium text-ink"
        >{shellTarget}</span
      >
    </span>
  {:else if session}
    {#if profiles.length && !threadModels.length}
      {@render model(false)}
      {@render permissions()}
    {:else if efforts.length || fastTier || profiles.length}
      <Popover.Root>
        <Popover.Trigger
          type="button"
          aria-label={`Model settings: ${modelName}${efforts.length ? ", " + effort : ""}${fast ? ", Fast" : ""}${currentProfile ? ", " + currentProfile : ""}`}
          title="Model settings"
          class="inline-flex min-h-8 min-w-0 max-w-full items-center justify-center gap-1.5 rounded-full px-2.5 text-body font-medium text-ink hover:bg-ui-muted aria-expanded:bg-ui-muted max-sm:min-h-11 max-sm:min-w-11 max-sm:gap-1 max-sm:px-1"
        >
          {#if available < 88}
            <Icon name={fast ? "flash" : "sliders"} />
          {:else}
            {#if fast}
              <span class="shrink-0 text-warning-ink"><Icon name="flash" size={14} /></span>
            {/if}
            <span class="min-w-0 max-w-56 truncate">{modelName}</span>
            {#if efforts.length && available >= 170}
              <span class="shrink-0 font-normal text-muted capitalize">{effort}</span>
            {/if}
            {#if currentProfile}
              <span
                class="min-w-0 max-w-28 truncate text-small text-working-ink"
                title={currentProfile}>{currentProfile}</span
              >
            {/if}
            <span class="shrink-0 text-muted"><Icon name="chevron" /></span>
          {/if}
        </Popover.Trigger>
        <Popover.Content
          side="top"
          align="end"
          sideOffset={8}
          collisionPadding={12}
          aria-label="Model settings"
          class="grid max-h-(--bits-popover-content-available-height) w-[min(304px,calc(100vw-24px))] grid-cols-[auto_minmax(0,1fr)] items-center gap-x-3 gap-y-2 overflow-y-auto px-4 py-3 text-body text-muted [&>button]:justify-self-end touch:[&_button]:min-h-11 touch:[&_button]:min-w-11"
        >
          {@render settings()}
        </Popover.Content>
      </Popover.Root>
    {:else}
      {@render model(false)}
    {/if}
  {/if}
</div>
