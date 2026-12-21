<script lang="ts">
  import type { Agent } from "./protocol";
  import * as Tooltip from "./ui/tooltip";

  let { agent }: { agent?: Agent } = $props();
  const used = $derived(agent?.context);
  const capacity = $derived(agent?.window);
  const percent = $derived(
    used != null && capacity && capacity > 0
      ? Math.min(100, Math.max(0, (used / capacity) * 100))
      : undefined,
  );
  const label = $derived(
    percent != null && used != null && capacity
      ? `Context usage: ${agent?.contextEstimated ? "about " : ""}${Math.round(percent)}% · ${used.toLocaleString()} of ${capacity.toLocaleString()} tokens`
      : "Context usage unavailable",
  );
</script>

<Tooltip.Root>
  <Tooltip.Trigger
    type="button"
    aria-label={label}
    class="grid size-7 max-sm:size-11 shrink-0 place-items-center rounded-full text-muted focus-visible:ring-2 focus-visible:ring-ring"
  >
    <svg
      viewBox="0 0 20 20"
      class="size-[18px] -rotate-90"
      fill="none"
      stroke-width="2.5"
      aria-hidden="true"
    >
      <circle
        cx="10"
        cy="10"
        r="8"
        stroke="var(--control)"
        stroke-dasharray={percent == null ? "3 2" : undefined}
      />
      {#if percent != null}
        <circle
          cx="10"
          cy="10"
          r="8"
          pathLength="100"
          stroke="currentColor"
          class={percent >= 90 ? "text-negative" : "text-ink"}
          stroke-dasharray={`${percent} 100`}
        />
      {/if}
    </svg>
  </Tooltip.Trigger>
  <Tooltip.Content role="tooltip" side="top" sideOffset={6}>{label}</Tooltip.Content>
</Tooltip.Root>
