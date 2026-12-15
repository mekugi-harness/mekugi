<script lang="ts">
  import { basename, statusText } from "./format";
  import { hub, type Machine } from "./hub.svelte";
  import { activity, threadName } from "./listings";
  import MachineList from "./MachineList.svelte";
  import Mark from "./Mark.svelte";
  import Path from "./Path.svelte";
  import { appearance, themes, type Theme } from "./theme.svelte";
  import { selectionHash } from "./transport";
  import Button from "./ui/Button.svelte";
  import Dot from "./ui/Dot.svelte";
  import Icon from "./ui/Icon.svelte";
  import { Skeleton } from "./ui/skeleton";
  import { compose, select, view } from "./view.svelte";

  let {
    onhide,
    onmachines,
    onswitcher,
    onnavigate,
  }: {
    onhide: () => void;
    onmachines: (machine?: Machine) => void;
    onswitcher: () => void;
    onnavigate: () => void;
  } = $props();

  const machine = $derived(hub.selected);
  const titleCounts = $derived.by(() => {
    const counts = new Map<string, number>();
    for (const thread of machine?.sessions ?? []) {
      const name = threadName(thread);
      counts.set(name, (counts.get(name) ?? 0) + 1);
    }
    return counts;
  });
  const folders = $derived.by(() => {
    const paths = new Map<string, number>();
    for (const { workspace } of machine?.sessions ?? []) {
      if (workspace) paths.set(workspace, (paths.get(workspace) ?? 0) + 1);
    }
    return paths;
  });
  const themeIcons = { system: "monitor", light: "sun", dark: "moon" } as const;
  const title = (theme: Theme) => theme[0].toUpperCase() + theme.slice(1);
  const row =
    "flex min-h-9 w-full min-w-0 items-center gap-2.5 rounded-control px-2.5 text-left transition-colors hover:bg-active aria-[current=page]:bg-active aria-[current=page]:font-medium aria-pressed:bg-active aria-pressed:font-medium max-sm:min-h-11 pointer-coarse:min-h-11";
  const heading = "px-2.5 text-small font-medium text-muted";
  const shortcut =
    typeof navigator !== "undefined" && /Mac/.test(navigator.platform) ? "⌘" : "Ctrl+";
</script>

<nav
  class="flex h-full min-h-0 flex-col px-2 pb-safe touch:[&_button]:min-h-11 touch:[&_button]:min-w-11"
  aria-label="Threads"
>
  <div class="flex h-bar shrink-0 items-center gap-0.5 pl-2.5 pt-safe">
    <span class="flex flex-1 items-center gap-2 text-base font-semibold tracking-[-0.02em]"
      ><Mark size={20} />Mekugi</span
    >
    <Button
      variant="quiet"
      icon="search"
      label="Quick switcher"
      title="Quick switcher ({shortcut}K)"
      tooltip
      onclick={onswitcher}
    />
    <Button
      variant="quiet"
      icon="sidebar"
      label="Hide sidebar"
      title="Hide sidebar ({shortcut}\)"
      tooltip
      onclick={onhide}
    />
  </div>
  {#if machine?.connection === "open"}
    <button
      type="button"
      class="{row} mt-1 shrink-0 font-medium"
      aria-current={view.newThread ? "page" : undefined}
      title="New thread on {machine.label}"
      onclick={() => {
        compose(machine.id);
        onnavigate();
      }}
    >
      <Icon name="compose" />New thread
    </button>
  {/if}

  <div class="mt-3 flex shrink-0 items-center justify-between text-muted">
    <h2 class={heading}>Machines</h2>
    <Button
      variant="quiet"
      icon="server"
      label="Manage machines"
      tooltip
      onclick={() => onmachines()}
    />
  </div>
  <!-- Keep absolutely positioned screen-reader labels inside each scroller. -->
  <div class="relative max-h-[30%] min-h-0 overflow-y-auto overscroll-contain">
    {#if hub.machines.length}
      <MachineList {onnavigate} />
    {:else}
      <p class="px-2.5 text-small text-muted">Connect a machine to see its threads here.</p>
    {/if}
  </div>
  <div class="relative mt-3 min-h-0 flex-1 overflow-y-auto overscroll-contain">
    {#if machine}
      {#if view.session || view.newThread}
        <button
          type="button"
          class="{row} justify-between text-small font-medium text-muted hover:text-ink"
          aria-label="Threads on {machine.label}"
          title="View all threads on {machine.label}"
          onclick={() => {
            select(machine.id);
            onnavigate();
          }}
        >
          Threads <Icon name="grid" size={14} />
        </button>
        {#if machine.listError && machine.connection === "open"}
          <button
            type="button"
            class="{row} text-small text-negative"
            onclick={() => machine.refreshThreads()}>List failed · Retry</button
          >
        {:else if machine.connection !== "open" && machine.sessions?.length}
          <p class={heading}>Last known threads</p>
        {:else if !machine.sessions?.length && machine.connection === "open"}
          {#if machine.refreshing}
            <Skeleton class="mx-2.5 h-7" aria-label="Loading threads" />
          {:else}
            <p class={heading}>No open threads</p>
          {/if}
        {/if}
        <ul class="grid gap-0.5">
          {#each machine.sessions ?? [] as thread (thread.id)}
            {@const status = statusText(thread.status)}
            {@const name = threadName(thread)}
            {@const duplicate = (titleCounts.get(name) ?? 0) > 1}
            <li class="min-w-0">
              <a
                class="{row} py-1.5 no-underline text-muted hover:text-ink aria-[current=page]:text-ink"
                href={machine.connection === "open"
                  ? selectionHash({ machine: machine.id, session: thread.id })
                  : undefined}
                aria-current={view.session === thread.id ? "page" : undefined}
                title={[name, thread.workspace, status].filter(Boolean).join("\n")}
                onclick={onnavigate}
              >
                <span class="flex min-w-0 flex-1 flex-col">
                  <span class="truncate leading-5">{name}</span>
                  {#if duplicate}
                    <span class="truncate text-small font-normal text-muted">
                      <Path path={thread.workspace || thread.id} />
                    </span>
                  {:else if thread.workspace}
                    <span class="sr-only">{thread.workspace}</span>
                  {/if}
                </span>
                {#if machine.connection === "open"}
                  {#if activity(thread) === "attention"}<span
                      class={thread.status.alert ? "text-negative" : "text-working-ink"}
                      ><Icon name="bell" size={14} /></span
                    >
                  {:else if thread.status.running}<Dot tone="running" />{/if}
                  <span class="sr-only">{status}</span>
                {/if}
              </a>
            </li>
          {/each}
        </ul>
      {:else if folders.size}
        <h2 class="{heading} flex h-9 items-center">Workspaces</h2>
        <button
          type="button"
          class={row}
          aria-pressed={!view.workspace}
          onclick={() => {
            view.workspace = undefined;
            onnavigate();
          }}
        >
          <Icon name="grid" /><span class="flex-1">All workspaces</span><span
            class="text-small text-muted tabular-nums">{machine.sessions?.length}</span
          >
        </button>
        {#each folders as [path, count] (path)}
          <button
            type="button"
            class={row}
            aria-pressed={view.workspace === path}
            title={path}
            onclick={() => {
              view.workspace = path;
              onnavigate();
            }}
          >
            <span class="text-muted"><Icon name="folder" /></span>
            <span class="min-w-0 flex-1 truncate"
              ><Path path={basename(path) || path} title={path} /></span
            >
            <span class="text-small text-muted tabular-nums">{count}</span>
          </button>
        {/each}
      {/if}
    {/if}
  </div>
  <div class="mt-2 shrink-0 py-2">
    <div class="flex items-center gap-1">
      <button type="button" class="{row} flex-1 font-medium" onclick={() => onmachines()}>
        <Icon name="sliders" />Manage machines
      </button>
      <Button
        variant="quiet"
        icon={themeIcons[appearance.choice]}
        label="Theme: {title(appearance.choice)}"
        tooltip
        onclick={() =>
          appearance.set(themes[(themes.indexOf(appearance.choice) + 1) % themes.length])}
      />
    </div>
    {#if appearance.storageError}<p role="status" class="mt-1 px-2.5 text-small text-muted">
        {appearance.storageError}
      </p>{/if}
  </div>
</nav>
