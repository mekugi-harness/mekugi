<script lang="ts">
  import { hub } from "./hub.svelte";
  import { activityCounts } from "./listings";
  import { select } from "./view.svelte";
  import Dot from "./ui/Dot.svelte";
  import Icon from "./ui/Icon.svelte";

  function revealSelection(row: HTMLElement) {
    row.scrollIntoView({ block: "nearest" });
  }

  let { onnavigate, details = false }: { onnavigate: () => void; details?: boolean } = $props();
</script>

<ul aria-label="Execution machines" class="grid gap-0.5">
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
        class={[
          "flex min-h-9 w-full items-center gap-2.5 rounded-control px-2.5 text-left transition-colors hover:bg-active max-sm:min-h-11 pointer-coarse:min-h-11",
          details
            ? "py-2.5 aria-[current=location]:bg-active"
            : "py-2 aria-[current=location]:bg-composer aria-[current=location]:shadow-sm",
          !current && "text-muted hover:text-ink",
        ]}
        aria-current={current ? "location" : undefined}
        {@attach current && !details ? revealSelection : undefined}
        title={`View threads on ${machine.label}\n${machine.endpoint}`}
        onclick={() => {
          select(machine.id);
          onnavigate();
        }}
      >
        <span class="relative flex w-4 flex-none justify-center">
          <Icon name="monitor" />
          <span class="absolute -right-0.5 -bottom-0.5 flex rounded-full bg-ground p-px">
            <Dot tone={state.tone || "idle"} size={6} />
          </span>
        </span>
        <span class="grid min-w-0 flex-1">
          <span class={["truncate", current && "font-medium"]}>{machine.label}</span>
          {#if details || hub.ambiguous(machine)}
            <span class="truncate font-mono text-small text-muted">{machine.endpoint}</span>
          {/if}
        </span>
        <span
          class={[
            "min-w-0 truncate text-small text-muted",
            !details && machine.connection === "open" && !counts?.working && "sr-only",
          ]}
        >
          <span class={!details && machine.connection === "open" ? "sr-only" : undefined}
            >{state.text}</span
          >
          {#if counts?.working}{#if details}
              ·
            {/if}{counts.working} working{/if}
        </span>
        {#if current && !details}
          <Icon name="check" size={14} />
        {/if}
        {#if counts?.attention}
          <span
            class="inline-flex shrink-0 items-center gap-1 text-small font-medium text-working-ink tabular-nums"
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
        {/if}
      </button>
    </li>
  {/each}
</ul>
