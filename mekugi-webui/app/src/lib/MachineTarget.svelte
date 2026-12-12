<script lang="ts">
  import { hub, type Machine } from "./hub.svelte";
  import { select } from "./view.svelte";
  import Dot from "./ui/Dot.svelte";
  import Icon from "./ui/Icon.svelte";

  let { machine }: { machine: Machine } = $props();
</script>

<button
  type="button"
  class="inline-flex min-h-8 max-w-full items-center gap-1.5 rounded-control px-1.5 text-small font-medium text-accent-ink hover:bg-accent-tint max-sm:min-h-11"
  title={machine.label + "\n" + machine.endpoint + "\n" + machine.state.text}
  aria-label="View threads on {machine.label}, {machine.state.text}{hub.ambiguous(machine)
    ? ', ' + machine.endpoint
    : ''}"
  onclick={() => select(machine.id)}
>
  <Dot tone={machine.state.tone || "idle"} />
  <span class="grid min-w-0 text-left">
    <span class="truncate">{machine.label}</span>
    {#if hub.ambiguous(machine)}
      <span class="truncate font-mono text-tiny text-muted">{machine.endpoint}</span>
    {/if}
  </span>
  <span class="flex-none"><Icon name="grid" size={13} /></span>
</button>
