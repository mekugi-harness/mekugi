<script lang="ts">
  import ListFilter from "@lucide/svelte/icons/list-filter";
  import SquarePen from "@lucide/svelte/icons/square-pen";
  import { hub } from "./hub.svelte";
  import { projectLabels } from "./listings";
  import MachineList from "./MachineList.svelte";
  import Mark from "./Mark.svelte";
  import Path from "./Path.svelte";
  import { appearance } from "./theme.svelte";
  import { useSettings } from "./Settings.svelte";
  import SettingsIcon from "@lucide/svelte/icons/settings";
  import { selectionHash } from "./transport";
  import Button from "./ui/Button.svelte";
  import ThreadCard from "./ThreadCard.svelte";
  import Icon from "./ui/Icon.svelte";
  import { Skeleton } from "./ui/skeleton";
  import { compose, select, view } from "./view.svelte";
  import "./ui/rail.css";

  let {
    onhide,
    onmachines,
    onswitcher,
    onnavigate,
  }: {
    onhide: () => void;
    onmachines: (trigger: HTMLElement) => void;
    onswitcher: (trigger: HTMLElement) => void;
    onnavigate: () => void;
  } = $props();

  const machine = $derived(hub.selected);
  let now = $state(Date.now());
  $effect(() => {
    if (!view.session && !view.newThread) return;
    now = Date.now();
    const timer = setInterval(() => (now = Date.now()), 60_000);
    return () => clearInterval(timer);
  });
  const folders = $derived.by(() => {
    const paths = new Map<string, number>();
    for (const { workspace } of machine?.sessions ?? []) {
      if (workspace) paths.set(workspace, (paths.get(workspace) ?? 0) + 1);
    }
    return paths;
  });
  const projects = $derived(projectLabels(folders.keys()));
  const openSettings = useSettings();
  const row =
    "flex w-full min-w-0 items-center gap-2.5 rounded-control px-2.5 text-left transition-colors max-sm:min-h-11 pointer-coarse:min-h-11";
  const listRow =
    "navigation-row min-h-8 text-body text-muted hover:text-ink aria-[current=page]:font-semibold aria-[current=page]:text-ink aria-pressed:font-semibold aria-pressed:text-ink";
  const heading = "px-2.5 text-small text-muted";
  const section = "text-small text-muted";
  const shortcut =
    typeof navigator !== "undefined" && /Mac/.test(navigator.platform) ? "⌘" : "Ctrl+";
</script>

<nav
  class="navigation-rail flex h-full min-h-0 flex-col border-r px-2 pb-safe touch:[&_button]:min-h-11 touch:[&_button]:min-w-11"
  aria-label="Threads"
>
  <div class="shrink-0">
    <div
      class="navigation-crown -mx-2 flex min-h-14 items-center justify-between gap-2 pt-safe pr-2.5 pl-4"
    >
      <span
        class="flex min-w-0 items-center gap-2 text-base font-[580] tracking-tight text-ink [&_img]:size-5"
      >
        <Mark /><span class="truncate">Mekugi</span>
      </span>
      <div class="flex shrink-0 items-center gap-1 text-muted">
        <Button
          variant="quiet"
          icon="search"
          label="Quick switcher"
          title="Search ({shortcut}K)"
          tooltip
          onclick={(event) => onswitcher(event.currentTarget)}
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
    </div>
    {#if machine?.connection === "open"}
      <button
        type="button"
        class="{row} navigation-row min-h-9 text-body text-(--mk-ink)"
        aria-current={view.newThread ? "page" : undefined}
        title="New thread on {machine.label}"
        onclick={() => {
          compose(machine.id);
          onnavigate();
        }}
      >
        <SquarePen size="1.0625rem" strokeWidth={1.65} aria-hidden="true" class="text-muted" />
        <span>New thread</span>
      </button>
    {/if}
  </div>
  <div class="relative mt-2 -mx-2 min-h-0 flex-1 overflow-y-auto overscroll-contain px-2 pb-3">
    {#if machine}
      {#if view.session || view.newThread}
        <button
          type="button"
          class="{row} {section} navigation-row mb-1 min-h-8 hover:text-ink"
          aria-label="Threads on {machine.label}"
          title="View all threads on {machine.label}"
          onclick={() => {
            select(machine.id);
            onnavigate();
          }}
        >
          <span class="flex-1">Threads</span>
          <ListFilter aria-hidden="true" size="0.9375rem" strokeWidth={1.65} />
        </button>
        {#if machine.listError && machine.connection === "open"}
          <button
            type="button"
            class="{row} min-h-8 text-small text-negative hover:bg-active/55"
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
        <ul class="grid gap-1">
          {#each machine.sessions ?? [] as thread (thread.id)}
            <li class="min-w-0">
              <ThreadCard
                {thread}
                {now}
                {onnavigate}
                machine={machine.label}
                project={thread.workspace ? projects.get(thread.workspace) : undefined}
                current={view.session === thread.id}
                href={machine.connection === "open"
                  ? selectionHash({ machine: machine.id, session: thread.id })
                  : undefined}
              />
            </li>
          {/each}
        </ul>
      {:else if folders.size}
        <h2 class="{section} flex min-h-8 items-center px-2.5">Workspaces</h2>
        <button
          type="button"
          class="{row} {listRow}"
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
            class="{row} {listRow}"
            aria-pressed={view.workspace === path}
            title={path}
            onclick={() => {
              view.workspace = path;
              onnavigate();
            }}
          >
            <span class="text-muted"><Icon name="folder" /></span>
            <span class="min-w-0 flex-1 truncate"
              ><Path path={projects.get(path) || path} title={path} /></span
            >
            <span class="text-small text-muted tabular-nums">{count}</span>
          </button>
        {/each}
      {/if}
    {/if}
  </div>
  <div
    class="navigation-divider mt-2 -mx-2 flex max-h-[30%] shrink-0 items-center gap-1 border-t px-2 py-2 text-muted"
  >
    <div class="min-w-0 flex-1 self-stretch overflow-y-auto overscroll-contain">
      {#if hub.machines.length}
        <MachineList {onnavigate} />
      {:else}
        <p class="px-2.5 text-small">Connect a machine to see its threads here.</p>
      {/if}
    </div>
    <Button
      variant="quiet"
      shape="icon"
      label="Settings"
      aria-haspopup="dialog"
      tooltip
      onclick={(event) => openSettings(undefined, undefined, event.currentTarget)}
    >
      <SettingsIcon aria-hidden="true" strokeWidth={1.65} />
    </Button>
    <Button
      variant="quiet"
      icon="server"
      label="Manage machines"
      tooltip
      onclick={(event) => onmachines(event.currentTarget)}
    />
  </div>
  {#if appearance.storageError}<p role="status" class="py-1 px-2.5 text-small text-muted">
      {appearance.storageError}
    </p>{/if}
</nav>

<style>
  .navigation-crown {
    background: var(--mk-wash);
  }
</style>
