<script lang="ts">
  import { shortcuts } from "./shortcuts.svelte";
  import { preferences } from "./preferences.svelte";
  import { semantic } from "./semantic.svelte";
  import { useSettings } from "./settings-context";
  import DisplaySettings from "./DisplaySettings.svelte";
  import { kbd } from "./ui/styles";
  import Switch from "./ui/Switch.svelte";
  import Button from "./ui/Button.svelte";
  import * as Popover from "./ui/popover";

  let {
    open = $bindable(false),
    hiddenHooks = 0,
    predictionsAvailable,
  }: { open?: boolean; hiddenHooks?: number; predictionsAvailable: boolean } = $props();

  const openSettings = useSettings();
  let trigger = $state<HTMLButtonElement>();
  const count = $derived(hiddenHooks + (hiddenHooks === 1 ? " hook" : " hooks") + " hidden");
  const label = $derived(hiddenHooks ? "Display settings (" + count + ")" : "Display settings");
</script>

<Popover.Root bind:open>
  <Popover.Trigger>
    {#snippet child({ props })}
      <Button
        bind:ref={trigger}
        variant="quiet"
        icon="sliders"
        {label}
        title={label + ": " + preferences.preset}
        {...props}
      />
    {/snippet}
  </Popover.Trigger>
  <Popover.Content
    align="end"
    sideOffset={6}
    collisionPadding={12}
    aria-label={label}
    class="grid max-h-[var(--bits-popover-content-available-height)] w-[min(308px,calc(100vw-24px))] gap-0 overflow-y-auto rounded-float p-2.5 text-body"
  >
    <div class="px-2 pt-1">
      <DisplaySettings compact />
      {#if predictionsAvailable}
        <div class="flex items-center justify-between gap-3">
          Predictions
          <Switch
            label="Predictions"
            checked={semantic.predictionsEnabled}
            onchange={(value) => semantic.setPredictions(value)}
          />
        </div>
      {/if}
    </div>
    {#if preferences.storageError}<p role="status" class="text-muted">
        {preferences.storageError}
      </p>{/if}
    <div class="mt-1 grid gap-0.5 border-t border-rule pt-1">
      {#each ["Hooks", "Debug"] as action}
        <button
          type="button"
          class="flex min-h-9 items-center gap-2 rounded-control px-2 hover:bg-active max-sm:min-h-11"
          aria-pressed={action === "Hooks"
            ? preferences.hooks === "all"
            : preferences.preset === "debug"}
          onclick={() =>
            action === "Hooks" ? preferences.toggleHooks() : preferences.toggleDebug()}
        >
          {action}
          {#if action === "Hooks" && hiddenHooks}<span class="text-small text-muted"
              >{hiddenHooks} hidden</span
            >{/if}
          <span class="ml-auto inline-flex gap-1 max-sm:hidden" aria-hidden="true">
            {#each shortcuts.label(action === "Hooks" ? "Hooks" : "Debug").split("+") as key}<kbd
                class={kbd}>{key}</kbd
              >{/each}
          </span>
        </button>
      {/each}
      <button
        type="button"
        class="flex min-h-9 items-center rounded-control px-2 hover:bg-active max-sm:min-h-11"
        onclick={() => {
          open = false;
          openSettings("Conversation", undefined, trigger);
        }}>Conversation settings…</button
      >
    </div>
  </Popover.Content>
</Popover.Root>
