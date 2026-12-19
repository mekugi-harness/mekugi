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
  import ModelControl from "./ModelControl.svelte";
  import Picker from "./ui/Picker.svelte";

  let {
    disabled = false,
    shellTarget,
    onerror,
    onmodels,
  }: {
    disabled?: boolean;
    shellTarget?: string;
    onerror: (message?: string) => void;
    onmodels?: (models: Model[], loaded: boolean) => void;
  } = $props();
  let available = $state(0);
  const stream = $derived(streams.current);
  let busy = $state(false);
  let threadModels = $state.raw<Model[]>([]);
  let modelsLoaded = $state(false);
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
          modelsLoaded = true;
        }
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
  $effect(() => onmodels?.(threadModels, modelsLoaded));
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

<!-- Use the space left by the actual tools and send controls, not the viewport.
     The same desktop can be a wide chat or a narrow split with Changes open. -->
<div bind:clientWidth={available} class="flex min-w-0 flex-1 items-center justify-end gap-0.5">
  {#if shellTarget}
    <span class="truncate px-1 text-small text-muted" title={shellTarget}>
      <span class:sr-only={available < 220}>Shell on{" "}</span><span class="font-medium text-ink"
        >{shellTarget}</span
      >
    </span>
  {:else if session}
    {#if threadModels.some((item) => !item.hidden)}
      <ModelControl
        models={threadModels.filter((item) => !item.hidden)}
        model={currentModel}
        effort={currentEffort}
        {fast}
        profile={currentProfile}
        compact={available < 88}
        showEffort={available >= 170}
        disabled={disabled || busy}
        onmodel={(model) => void update({ model })}
        oneffort={(effort) => void update({ effort: effort as ReasoningEffort })}
        onfast={fastTier
          ? () => void update({ serviceTier: fast ? "default" : fastTier })
          : undefined}
        extra={profiles.length ? permissions : undefined}
      />
    {:else}
      {#if currentModel}
        <span class="min-w-0 max-w-36 truncate px-1.5 text-small text-muted">{currentModel}</span>
      {/if}
      {#if profiles.length}{@render permissions()}{/if}
    {/if}
  {/if}
</div>
