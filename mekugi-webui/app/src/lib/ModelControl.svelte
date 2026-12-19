<script lang="ts">
  import type { Snippet } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import Button from "./ui/Button.svelte";
  import * as Dialog from "./ui/dialog";
  import RadioChoices from "./ui/RadioChoices.svelte";
  import type { Model } from "./protocol";
  import { formatEffortLabel } from "./persistent";
  import Icon from "./ui/Icon.svelte";
  import * as Popover from "./ui/popover";

  let {
    open = $bindable(false),
    models,
    model,
    effort,
    automatic = false,
    fast,
    profile,
    compact = false,
    showEffort = true,
    disabled = false,
    onmodel,
    oneffort,
    onfast,
    extra,
  }: {
    open?: boolean;
    models: Model[];
    model: string;
    effort: string;
    automatic?: boolean;
    fast?: boolean;
    profile?: string;
    compact?: boolean;
    showEffort?: boolean;
    disabled?: boolean;
    onmodel: (model: string) => void;
    oneffort: (effort: string) => void;
    onfast?: () => void;
    extra?: Snippet;
  } = $props();

  const current = $derived(models.find((item) => item.id === model || item.model === model));
  const name = $derived(current?.displayName || model || "Model");
  const levels = $derived(
    current?.supportedReasoningEfforts?.map((item) => item.reasoningEffort) ?? [],
  );
  const defaultEffort = $derived(current?.defaultReasoningEffort);
  const implicitDefault = $derived(
    automatic && (!defaultEffort || !levels.includes(defaultEffort)),
  );
  const activeEffort = $derived(effort || (implicitDefault ? "Default" : defaultEffort) || "");
  const mobile = new MediaQuery("(max-width: 39.999rem)");
  const speedLabel = $derived(onfast ? (fast ? ", Fast on" : ", Fast off") : "");
  const activeFast = $derived(!!onfast && fast);
  const modelLabels = $derived(
    new Map(
      models.map((item) => [item.id || item.model, item.displayName || item.model || item.id]),
    ),
  );
  const efforts = $derived(implicitDefault ? ["Default", ...levels] : levels);
  const trigger = $derived({
    title: "Model settings",
    "aria-label": `Model settings: ${name}${levels.length && activeEffort ? ", " + activeEffort : ""}${speedLabel}${profile ? ", " + profile : ""}`,
    class:
      "inline-flex min-h-8 min-w-0 max-w-full items-center justify-center gap-1.5 rounded-control px-2.5 text-body font-medium text-(--mk-ink) hover:bg-ui-muted aria-expanded:bg-ui-accent max-sm:min-h-11 max-sm:min-w-11 max-sm:gap-1 max-sm:px-1 pointer-coarse:min-h-11",
  });
  const heading = "px-2.5 pb-1 text-small leading-[1.125rem] text-muted";
</script>

{#snippet currentSettings()}
  {#if compact}
    <span class:text-warning-ink={activeFast}><Icon name={activeFast ? "flash" : "sliders"} /></span
    >
  {:else}
    <span class="min-w-0 max-w-56 truncate">{name}</span>
    {#if showEffort && levels.length && activeEffort}
      <span class="shrink-0 font-normal text-muted capitalize"
        >{formatEffortLabel(activeEffort)}</span
      >
    {/if}
    {#if activeFast}
      <span class="shrink-0 text-warning-ink"><Icon name="flash" size={14} /></span>
    {/if}
    {#if profile && showEffort}
      <span class="min-w-0 max-w-28 truncate text-small text-muted" title={profile}>{profile}</span>
    {/if}
    <span class="shrink-0 text-muted"><Icon name="chevron" /></span>
  {/if}
{/snippet}

{#snippet choices()}
  <div
    class={[
      "grid grid-cols-1",
      (levels.length || onfast) && "sm:grid-cols-[minmax(0,1fr)_minmax(0,1.1fr)]",
    ]}
  >
    <div class="px-2.5 pb-2.5 max-sm:px-3">
      <h2 class={heading}>Model</h2>
      <div class="sm:max-h-56 sm:overflow-y-auto sm:overscroll-contain">
        <RadioChoices
          rows
          label="Model"
          options={[...modelLabels.keys()]}
          value={current?.id || current?.model || ""}
          {disabled}
          onchange={onmodel}
        >
          {#snippet children(id)}
            <span class="min-w-0 truncate" title={modelLabels.get(id)}>{modelLabels.get(id)}</span>
          {/snippet}
        </RadioChoices>
      </div>
    </div>
    {#if levels.length || onfast}
      <div
        class="border-(--mk-edge) px-2.5 pb-2.5 max-sm:border-t max-sm:px-3 max-sm:pt-2 sm:border-l"
      >
        {#if levels.length}
          <h2 class={heading}>Reasoning</h2>
          <RadioChoices
            rows
            label="Reasoning effort"
            options={efforts}
            value={activeEffort}
            {disabled}
            onchange={(level) =>
              oneffort(automatic && (level === defaultEffort || level === "Default") ? "" : level)}
          >
            {#snippet children(level)}<span class="capitalize">{formatEffortLabel(level)}</span
              >{/snippet}
          </RadioChoices>
        {/if}
        {#if onfast}
          <div class="mx-1 mt-2.5">
            <RadioChoices
              label="Speed"
              options={["Standard", "Fast"]}
              value={fast ? "Fast" : "Standard"}
              {disabled}
              onchange={() => onfast?.()}
            >
              {#snippet children(speed)}
                {#if speed === "Fast"}<Icon name="flash" size={14} />{/if}
                {speed}
              {/snippet}
            </RadioChoices>
          </div>
        {/if}
      </div>
    {/if}
  </div>
  {#if extra}
    <div
      class="flex flex-wrap items-center justify-between gap-2 border-t border-(--mk-edge) px-3.5 py-2 text-body"
    >
      <span class="text-muted">Permissions</span>
      {@render extra()}
    </div>
  {/if}
{/snippet}

{#if mobile.current}
  <Dialog.Root bind:open>
    <Dialog.Trigger {...trigger}>{@render currentSettings()}</Dialog.Trigger>
    <Dialog.Content
      showCloseButton={false}
      aria-describedby={undefined}
      class="flex max-h-[83dvh] flex-col overflow-hidden rounded-t-2xl p-0 text-body shadow-float max-sm:max-h-[83dvh] max-sm:pb-[max(0.5rem,env(safe-area-inset-bottom))]"
    >
      <header class="flex min-h-14 shrink-0 items-center justify-between px-3">
        <Dialog.Title class="text-[1.08rem] font-[550]">Model settings</Dialog.Title>
        <Dialog.Close>
          {#snippet child({ props })}<Button
              {...props}
              icon="close"
              label="Close model settings"
              variant="quiet"
            />{/snippet}
        </Dialog.Close>
      </header>
      <div class="min-h-0 overflow-y-auto overscroll-contain">{@render choices()}</div>
    </Dialog.Content>
  </Dialog.Root>
{:else}
  <Popover.Root bind:open>
    <Popover.Trigger {...trigger}>{@render currentSettings()}</Popover.Trigger>
    <Popover.Content
      side="top"
      align="end"
      sideOffset={8}
      collisionPadding={12}
      aria-label="Model settings"
      class="max-h-(--bits-popover-content-available-height) w-[min(28.2rem,calc(100vw-24px))] gap-0 overflow-y-auto rounded-[0.9375rem] border border-(--mk-edge) p-0 pt-3 shadow-float ring-0"
    >
      {@render choices()}
    </Popover.Content>
  </Popover.Root>
{/if}
