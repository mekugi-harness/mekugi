<script lang="ts">
  import { basename, statusText } from "./format";
  import { hub } from "./hub.svelte";
  import { activity, threadName } from "./listings";
  import MachineList from "./MachineList.svelte";
  import Mark from "./Mark.svelte";
  import Path from "./Path.svelte";
  import { appearance } from "./theme.svelte";
  import { useSettings } from "./Settings.svelte";
  import SettingsIcon from "@lucide/svelte/icons/settings";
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
    onmachines: (trigger: HTMLElement) => void;
    onswitcher: (trigger: HTMLElement) => void;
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
  const openSettings = useSettings();
  const row =
    "flex w-full min-w-0 items-center gap-2.5 rounded-control px-2.5 text-left transition-colors max-sm:min-h-11 pointer-coarse:min-h-11";
  const listRow =
    "min-h-8 text-body text-muted hover:bg-active/55 hover:text-ink aria-[current=page]:bg-active aria-[current=page]:font-semibold aria-[current=page]:text-ink aria-pressed:bg-active aria-pressed:font-semibold aria-pressed:text-ink";
  const heading = "px-2.5 text-small text-muted";
  const section = "text-tiny font-semibold tracking-wide text-muted uppercase";
  const shortcut =
    typeof navigator !== "undefined" && /Mac/.test(navigator.platform) ? "⌘" : "Ctrl+";
</script>

<nav
  class="flex h-full min-h-0 flex-col px-2 pb-safe touch:[&_button]:min-h-11 touch:[&_button]:min-w-11"
  aria-label="Threads"
>
  <div class="shrink-0 border-b border-rule px-1 pt-safe pb-2">
    <div class="flex min-h-12 items-center justify-between gap-2 px-1">
      <span
        class="flex min-w-0 items-center gap-2 pl-1 text-base font-semibold text-ink [&_img]:size-5"
      >
        <Mark /><span class="truncate">Mekugi</span>
      </span>
      <div class="flex shrink-0 items-center">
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
        class="{row} mt-1 min-h-9 bg-raised text-body font-medium text-ink hover:bg-active aria-[current=page]:bg-active"
        aria-current={view.newThread ? "page" : undefined}
        title="New thread on {machine.label}"
        onclick={() => {
          compose(machine.id);
          onnavigate();
        }}
      >
        <Icon name="compose" size={18} />New thread
      </button>
    {/if}
  </div>
  <div class="relative mt-2 min-h-0 flex-1 overflow-y-auto overscroll-contain">
    {#if machine}
      {#if view.session || view.newThread}
        <button
          type="button"
          class="{row} {section} mb-1 min-h-8 hover:bg-active/55 hover:text-ink"
          aria-label="Threads on {machine.label}"
          title="View all threads on {machine.label}"
          onclick={() => {
            select(machine.id);
            onnavigate();
          }}
        >
          <Icon name="grid" size={14} />
          <span class="flex-1">Threads</span>
          {#if machine.sessions?.length}
            <span class="tabular-nums font-normal">{machine.sessions.length}</span>
          {/if}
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
        <ul class="grid gap-px">
          {#each machine.sessions ?? [] as thread (thread.id)}
            {@const status = statusText(thread.status)}
            {@const name = threadName(thread)}
            {@const duplicate = (titleCounts.get(name) ?? 0) > 1}
            <li class="min-w-0">
              <a
                class={[
                  row,
                  "py-1 no-underline",
                  machine.connection === "open" ? listRow : "min-h-8 text-body text-muted",
                ]}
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
              ><Path path={basename(path) || path} title={path} /></span
            >
            <span class="text-small text-muted tabular-nums">{count}</span>
          </button>
        {/each}
      {/if}
    {/if}
  </div>
  <div
    class="mt-2 relative max-h-[30%] shrink-0 overflow-y-auto overscroll-contain border-t border-border pt-2"
  >
    {#if hub.machines.length}
      <MachineList {onnavigate} />
    {:else}
      <p class="px-2.5 text-small text-muted">Connect a machine to see its threads here.</p>
    {/if}
  </div>
  <div class="shrink-0 py-1.5">
    <div class="flex items-center gap-1 text-muted">
      <button
        type="button"
        class="{row} min-h-9 flex-1 text-body font-medium hover:bg-active hover:text-ink"
        aria-label="Settings"
        aria-haspopup="dialog"
        onclick={(event) => openSettings(undefined, undefined, event.currentTarget)}
      >
        <SettingsIcon aria-hidden="true" size={16} strokeWidth={1.7} /> Settings
      </button>
      <Button
        variant="quiet"
        icon="server"
        label="Manage machines"
        tooltip
        onclick={(event) => onmachines(event.currentTarget)}
      />
    </div>
    {#if appearance.storageError}<p role="status" class="mt-1 px-2.5 text-small text-muted">
        {appearance.storageError}
      </p>{/if}
  </div>
</nav>
