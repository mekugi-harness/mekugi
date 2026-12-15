<script lang="ts">
  import type { Snippet } from "svelte";
  import type { Model } from "./protocol";
  import Icon from "./ui/Icon.svelte";
  import * as Popover from "./ui/popover";

  let {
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
  const activeEffort = $derived(effort || defaultEffort || "");
  const speedLabel = $derived(fast ? ", Fast on" : onfast ? ", Fast off" : "");
  const choice =
    "inline-flex min-h-8 min-w-0 items-center gap-1.5 rounded-md border border-transparent px-2.5 text-start text-body text-muted hover:bg-ui-muted hover:text-ink focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-accent aria-pressed:border-line aria-pressed:bg-ui-accent aria-pressed:text-ink disabled:opacity-60 max-sm:min-h-11 pointer-coarse:min-h-11";
</script>

<Popover.Root>
  <Popover.Trigger
    type="button"
    title="Model settings"
    aria-label={`Model settings: ${name}${levels.length && activeEffort ? ", " + activeEffort : ""}${speedLabel}${profile ? ", " + profile : ""}`}
    class="inline-flex min-h-8 min-w-0 max-w-full items-center justify-center gap-1.5 rounded-full px-2.5 text-body font-medium text-ink hover:bg-ui-muted focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-accent aria-expanded:bg-ui-accent max-sm:min-h-11 max-sm:min-w-11 max-sm:gap-1 max-sm:px-1 pointer-coarse:min-h-11"
  >
    {#if compact}
      <span class:text-warning-ink={fast}><Icon name={fast ? "flash" : "sliders"} /></span>
    {:else}
      <span class="min-w-0 max-w-56 truncate">{name}</span>
      {#if showEffort && levels.length && activeEffort}
        <span class="shrink-0 font-normal text-muted capitalize">{activeEffort}</span>
      {/if}
      {#if fast}
        <span class="shrink-0 text-warning-ink"><Icon name="flash" size={14} /></span>
      {/if}
      {#if profile && showEffort}
        <span class="min-w-0 max-w-28 truncate text-small text-working-ink" title={profile}
          >{profile}</span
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
    class="max-h-(--bits-popover-content-available-height) w-[min(28.5rem,calc(100vw-24px))] gap-0 overflow-y-auto rounded-xl p-0 shadow-float"
  >
    <div
      class={["grid", (levels.length || onfast) && "sm:grid-cols-[minmax(0,1fr)_minmax(0,1.15fr)]"]}
    >
      <div class="space-y-1.5 px-3 py-3" role="group" aria-label="Model">
        <h2 class="px-1 text-small font-medium text-muted">Model</h2>
        <div class="grid max-h-48 gap-0.5 overflow-y-auto overscroll-contain">
          {#each models as item (item.id || item.model)}
            {@const id = item.id || item.model}
            {@const selected = current === item}
            <button
              type="button"
              class={choice}
              title={item.displayName || item.model || item.id}
              aria-pressed={selected}
              {disabled}
              onclick={() => !selected && onmodel(id)}
            >
              <span class="min-w-0 flex-1 truncate"
                >{item.displayName || item.model || item.id}</span
              >
              {#if selected}<Icon name="check" size={14} />{/if}
            </button>
          {/each}
        </div>
      </div>
      {#if levels.length || onfast}
        <div class="space-y-3 border-t border-rule px-3 py-3 sm:border-t-0 sm:border-l">
          {#if levels.length}
            <div class="space-y-1.5" role="group" aria-label="Reasoning effort">
              <h2 class="px-1 text-small font-medium text-muted">Reasoning</h2>
              <div class="flex flex-wrap gap-0.5">
                {#if automatic && (!defaultEffort || !levels.includes(defaultEffort))}
                  <button
                    type="button"
                    class={choice}
                    title="Model default effort"
                    aria-pressed={!effort}
                    {disabled}
                    onclick={() => oneffort("")}>Default</button
                  >
                {/if}
                {#each levels as level (level)}
                  <button
                    type="button"
                    class={choice + " capitalize"}
                    aria-pressed={activeEffort === level}
                    {disabled}
                    onclick={() => oneffort(automatic && level === defaultEffort ? "" : level)}
                    >{level}</button
                  >
                {/each}
              </div>
            </div>
          {/if}
          {#if onfast}
            <div class="space-y-1.5" role="group" aria-label="Speed">
              <h2 class="px-1 text-small font-medium text-muted">Speed</h2>
              <div class="flex gap-0.5">
                <button
                  type="button"
                  class={choice}
                  aria-pressed={!fast}
                  {disabled}
                  onclick={() => fast && onfast?.()}>Standard</button
                >
                <button
                  type="button"
                  class={choice}
                  aria-pressed={!!fast}
                  {disabled}
                  onclick={() => !fast && onfast?.()}><Icon name="flash" size={14} /> Fast</button
                >
              </div>
            </div>
          {/if}
        </div>
      {/if}
    </div>
    {#if extra}
      <div class="flex items-center justify-between gap-2 border-t border-rule px-4 py-2">
        <span class="text-small text-muted">Permissions</span>
        {@render extra()}
      </div>
    {/if}
  </Popover.Content>
</Popover.Root>
