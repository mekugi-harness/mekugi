<script lang="ts">
  import { hub, type Machine } from "./hub.svelte";
  import { select } from "./view.svelte";
  import Dot from "./ui/Dot.svelte";
  import Laptop from "@lucide/svelte/icons/laptop";

  let { machine, threadTitle }: { machine: Machine; threadTitle?: string } = $props();
</script>

<button
  type="button"
  class="inline-flex min-h-8 min-w-0 max-w-full items-center gap-2 rounded-control px-1.5 text-left text-body text-muted hover:bg-raised hover:text-ink max-sm:min-h-11 max-sm:gap-1.5 max-sm:px-0.5 max-sm:text-small"
  title={[threadTitle, machine.label, machine.endpoint, machine.state.text]
    .filter(Boolean)
    .join("\n")}
  aria-label="View threads on {machine.label}, {machine.state.text}{hub.ambiguous(machine)
    ? ', ' + machine.endpoint
    : ''}"
  onclick={() => select(machine.id)}
>
  {#if machine.connection === "open"}
    <Laptop class="size-4 shrink-0 max-sm:hidden" strokeWidth={1.65} aria-hidden="true" />
  {:else}
    <Dot tone={machine.state.tone || "idle"} />
  {/if}
  <span class="grid min-w-0 text-left">
    <span class="flex min-w-0 flex-col max-sm:flex-row max-sm:gap-1">
      <Laptop
        class="size-3.5 shrink-0 self-center sm:hidden"
        strokeWidth={1.65}
        aria-hidden="true"
      />
      <span class="truncate">{machine.label}</span>
      {#if hub.ambiguous(machine)}
        <span class="truncate font-mono text-tiny text-muted max-sm:max-w-[60%]"
          >{machine.endpoint}</span
        >
      {/if}
    </span>
    {#if threadTitle}
      <span class="order-first truncate text-body font-semibold text-ink sm:hidden"
        >{threadTitle}</span
      >
    {/if}
  </span>
</button>
