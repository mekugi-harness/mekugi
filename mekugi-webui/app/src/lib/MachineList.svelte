<script lang="ts">
  import { hub } from "./hub.svelte";
  import { activityCounts } from "./listings";
  import { select } from "./view.svelte";
  import Dot from "./ui/Dot.svelte";
  import Icon from "./ui/Icon.svelte";

  let { onnavigate, details = false }: { onnavigate: () => void; details?: boolean } = $props();
</script>

<ul aria-label="Execution machines" class="grid gap-1">
  {#each hub.machines as machine (machine.id)}
    {@const state = machine.state}
    {@const counts =
      machine.connection === "open" && !machine.listError && machine.sessions
        ? activityCounts(machine.sessions)
        : undefined}
    {@const current = machine === hub.selected}
    <li class="min-w-0">
      <button
        type="button"
        class="flex min-h-14 w-full items-center gap-3 rounded-card px-3 py-2 text-left transition-colors hover:bg-active aria-[current=location]:bg-surface aria-[current=location]:text-accent-ink aria-[current=location]:shadow-sheet aria-[current=location]:ring-1 aria-[current=location]:ring-accent/30"
        aria-current={current ? "location" : undefined}
        title={machine.label + "\n" + machine.endpoint}
        onclick={() => {
          select(machine.id);
          onnavigate();
        }}
      >
        <span class={["flex flex-none", !current && "text-muted"]}
          ><Icon name="server" size={18} /></span
        >
        <span class="flex min-w-0 flex-1 flex-col gap-0.5">
          <span class="truncate font-semibold">{machine.label}</span>
          <span class="flex items-center gap-1.5 text-small text-muted">
            <Dot tone={state.tone || "idle"} size={6} />
            <span class="truncate"
              >{state.text}{counts?.working ? " · " + counts.working + " working" : ""}</span
            >
          </span>
          {#if details || hub.ambiguous(machine)}<span
              class="truncate font-mono text-small text-muted">{machine.endpoint}</span
            >{/if}
        </span>
        {#if counts?.attention}
          <span
            class="inline-flex items-center gap-1 rounded-chip bg-working-tint px-1.5 py-0.5 text-small font-medium text-working-ink tabular-nums"
            title="Needs attention"
          >
            <Icon name="bell" size={13} />{counts.attention}<span class="sr-only"
              >{counts.attention === 1
                ? " thread needs attention"
                : " threads need attention"}</span
            >
          </span>
        {:else if machine.listError && machine.connection === "open"}
          <span class="text-small text-negative">List failed</span>
        {:else if current}
          <Icon name="check" />
        {/if}
      </button>
    </li>
  {/each}
</ul>
