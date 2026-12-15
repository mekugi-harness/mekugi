<script lang="ts">
  import { preferences } from "./preferences.svelte";
  import { semantic } from "./semantic.svelte";
  import { useSettings } from "./Settings.svelte";
  import DisplaySettings, { displaySegment } from "./DisplaySettings.svelte";
  import Button from "./ui/Button.svelte";
  import * as Popover from "./ui/popover";
  import * as ToggleGroup from "./ui/toggle-group";

  let {
    hiddenHooks = 0,
    predictionsAvailable,
  }: { hiddenHooks?: number; predictionsAvailable: boolean } = $props();

  const openSettings = useSettings();
  const shortcut = /Mac/.test(navigator.platform) ? "⌘⇧" : "Ctrl+Shift+";
  let open = $state(false);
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
    class="grid max-h-[var(--bits-popover-content-available-height)] w-[min(308px,calc(100vw-24px))] gap-1 overflow-y-auto p-4 text-body"
  >
    <DisplaySettings compact />
    {#if predictionsAvailable}
      <div class="flex items-center justify-between gap-3">
        Predictions
        <ToggleGroup.Root
          type="single"
          bind:value={
            () => (semantic.predictionsEnabled ? "on" : "off"),
            (value) => {
              if (value) semantic.setPredictions(value === "on");
            }
          }
          spacing={1}
          class="grid w-28 grid-cols-2 gap-0.5 rounded-control bg-active/80 p-0.5"
          aria-label="Predictions"
        >
          {#each ["off", "on"] as option (option)}
            <ToggleGroup.Item value={option} class={displaySegment}
              >{option === "on" ? "On" : "Off"}</ToggleGroup.Item
            >
          {/each}
        </ToggleGroup.Root>
      </div>
    {/if}
    {#if preferences.storageError}<p role="status" class="text-muted">
        {preferences.storageError}
      </p>{/if}
    <div class="mt-2 border-t border-rule pt-2">
      {#if hiddenHooks}<p class="px-2.5 py-1 text-muted">{count}</p>{/if}
      <Button
        variant="quiet"
        class="w-full justify-start"
        onclick={() => {
          open = false;
          openSettings("Conversation", undefined, trigger);
        }}>Conversation settings…</Button
      >
    </div>
    <div class="mt-1 flex justify-between text-small text-muted max-sm:hidden">
      <span>Hooks <kbd>{shortcut}H</kbd></span>
      <span>Debug <kbd>{shortcut}D</kbd></span>
    </div>
  </Popover.Content>
</Popover.Root>
