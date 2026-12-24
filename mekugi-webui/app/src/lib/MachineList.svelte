<script lang="ts">
  import Laptop from "@lucide/svelte/icons/laptop";
  import { hub, type Machine } from "./hub.svelte";
  import { activityCounts } from "./listings";
  import { select } from "./view.svelte";
  import * as DropdownMenu from "./ui/dropdown-menu";
  import Dot from "./ui/Dot.svelte";
  import Icon from "./ui/Icon.svelte";

  function revealSelection(row: HTMLElement) {
    row.scrollIntoView({ block: "nearest" });
  }

  function machineCounts(machine: (typeof hub.machines)[number]) {
    return machine.connection === "open" && !machine.listError && machine.sessions
      ? activityCounts(machine.sessions)
      : undefined;
  }

  function machineHealth(machine: (typeof hub.machines)[number]) {
    const state = machine.state;
    const counts = machineCounts(machine);
    return counts?.working ? `${state.text} · ${counts.working} working` : state.text;
  }

  let {
    onnavigate,
    onselect,
    details = false,
  }: {
    onnavigate: () => void;
    onselect?: (machineId: string) => void;
    details?: boolean;
  } = $props();
  function pick(machineId: string) {
    if (onselect) onselect(machineId);
    else select(machineId);
    onnavigate();
  }
  const useDropdown = $derived(!details && hub.machines.length > 1);
  const activeMachine = $derived(hub.allMachines ? undefined : hub.selected);
  const label = $derived(
    activeMachine?.label ?? (hub.allMachines ? "All machines" : "Choose a machine"),
  );
  const health = $derived(
    activeMachine
      ? machineHealth(activeMachine)
      : `${hub.connectedCount} of ${hub.machines.length} connected`,
  );
</script>

{#snippet summary(machine: Machine, current: boolean)}
  {@const counts = machineCounts(machine)}
  <span class="relative flex w-4 flex-none justify-center">
    <Laptop aria-hidden="true" size="1rem" strokeWidth={1.65} />
    <span class="absolute -right-0.5 -bottom-0.5 flex rounded-full bg-ground p-px">
      <Dot tone={machine.state.tone || "idle"} size={6} />
    </span>
  </span>
  <span class="grid min-w-0 flex-1">
    <span class={["truncate", current && "font-medium"]}>{machine.label}</span>
    {#if hub.ambiguous(machine)}
      <span class="truncate font-mono text-small text-muted">{machine.endpoint}</span>
    {/if}
    <span class="truncate text-small text-muted">{machineHealth(machine)}</span>
  </span>
  {#if counts?.attention}
    <span
      class="inline-flex shrink-0 items-center gap-1 text-small font-medium text-working-ink tabular-nums"
      title="Needs attention"
    >
      <Icon name="bell" size={13} />{counts.attention}<span class="sr-only"
        >{counts.attention === 1 ? " thread needs attention" : " threads need attention"}</span
      >
    </span>
  {:else if machine.listError && machine.connection === "open"}
    <span class="text-small text-negative">List failed</span>
  {/if}
{/snippet}

{#if useDropdown}
  <DropdownMenu.Root>
    <DropdownMenu.Trigger>
      {#snippet child({ props })}
        <button
          type="button"
          {...props}
          class="navigation-row flex min-h-9 w-full items-center gap-2 rounded-control px-1.5 py-1.5 text-left text-[.8125rem] text-ink transition-colors aria-expanded:bg-active max-sm:min-h-11 pointer-coarse:min-h-11"
          aria-current={activeMachine || hub.allMachines ? "location" : undefined}
          aria-label="Switch machine: {label} ({health})"
          title={activeMachine?.endpoint ?? label}
        >
          {#if activeMachine}
            {@render summary(activeMachine, true)}
          {:else}
            <Icon name="server" />
            <span class="grid min-w-0 flex-1">
              <span class="truncate font-medium">{label}</span>
              <span class="truncate text-small text-muted">{health}</span>
            </span>
          {/if}
          <span class="shrink-0 text-muted"><Icon name="chevron" size={14} /></span>
        </button>
      {/snippet}
    </DropdownMenu.Trigger>
    <DropdownMenu.Content
      side="top"
      align="start"
      sideOffset={6}
      collisionPadding={8}
      loop
      aria-label="Execution machines"
      class="w-60"
    >
      <DropdownMenu.Group>
        <DropdownMenu.Item
          class="gap-2 px-2 py-1.5"
          aria-current={hub.allMachines || undefined}
          onSelect={() => {
            select(undefined);
            onnavigate();
          }}
        >
          <Icon name="server" />
          <span class="flex-1">All machines</span>
          <span class="text-small tabular-nums text-muted">{hub.machines.length}</span>
          {#if hub.allMachines}<Icon name="check" size={14} />{/if}
        </DropdownMenu.Item>
      </DropdownMenu.Group>
      <DropdownMenu.Separator />
      <DropdownMenu.Group>
        {#each hub.machines as machine (machine.id)}
          {@const current = machine === activeMachine}
          <DropdownMenu.Item
            class="gap-2 px-2 py-1.5"
            aria-current={current || undefined}
            onSelect={() => pick(machine.id)}
          >
            {@render summary(machine, current)}
            {#if current}<Icon name="check" size={14} />{/if}
          </DropdownMenu.Item>
        {/each}
      </DropdownMenu.Group>
    </DropdownMenu.Content>
  </DropdownMenu.Root>
{:else}
  <ul aria-label="Execution machines" class="grid gap-0.5">
    {#each hub.machines as machine (machine.id)}
      {@const state = machine.state}
      {@const counts = machineCounts(machine)}
      {@const health = machineHealth(machine)}
      {@const current = machine === hub.selected}
      <li class="min-w-0">
        <button
          type="button"
          class={[
            "flex min-h-9 w-full items-center rounded-control text-left transition-colors max-sm:min-h-11 pointer-coarse:min-h-11",
            details
              ? "gap-2.5 px-2.5 py-2.5 hover:bg-active aria-[current=location]:bg-active"
              : "navigation-row gap-2 px-1.5 py-1.5 text-ink text-[.8125rem]",
            !details && hub.machines.length > 1 && "aria-[current=location]:bg-active",
            !current && "text-muted hover:text-ink",
          ]}
          aria-current={current ? "location" : undefined}
          {@attach current && !details ? revealSelection : undefined}
          title={`View threads on ${machine.label}\n${machine.endpoint}`}
          onclick={() => pick(machine.id)}
        >
          <span class="relative flex w-4 flex-none justify-center">
            {#if details}<Icon name="monitor" />{:else}<Laptop
                aria-hidden="true"
                size="1rem"
                strokeWidth={1.65}
              />{/if}
            <span class="absolute -right-0.5 -bottom-0.5 flex rounded-full bg-ground p-px">
              <Dot tone={state.tone || "idle"} size={6} />
            </span>
          </span>
          <span class="grid min-w-0 flex-1">
            <span class={["truncate", current && "font-medium"]}>{machine.label}</span>
            {#if details || hub.ambiguous(machine)}
              <span class="truncate font-mono text-small text-muted">{machine.endpoint}</span>
            {/if}
            {#if !details}
              <span class="truncate text-small text-muted">
                {health}
              </span>
            {/if}
          </span>
          {#if details}
            <span class="min-w-0 truncate text-small text-muted">
              {health}
            </span>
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
{/if}
