<script lang="ts">
  import Check from "@lucide/svelte/icons/check";
  import ChevronRight from "@lucide/svelte/icons/chevron-right";
  import GitBranch from "@lucide/svelte/icons/git-branch";
  import ListFilter from "@lucide/svelte/icons/list-filter";
  import MessagesSquare from "@lucide/svelte/icons/messages-square";
  import SquarePen from "@lucide/svelte/icons/square-pen";
  import { SvelteSet } from "svelte/reactivity";
  import { acp, type AcpListedRow } from "./acp.svelte";
  import { hub, type Machine } from "./hub.svelte";
  import type { Listed } from "./protocol";
  import { projectLabels, threadName, workspaceGroups } from "./listings";
  import MachineList from "./MachineList.svelte";
  import SidebarUsage from "./SidebarUsage.svelte";
  import { buildSidebarUsageState, type SidebarUsageState } from "./usage";
  import Mark from "./Mark.svelte";
  import Path from "./Path.svelte";
  import { appearance } from "./theme.svelte";
  import { useSettings } from "./settings-context";
  import SettingsIcon from "@lucide/svelte/icons/settings";

  import Button from "./ui/Button.svelte";
  import Dialog from "./ui/Dialog.svelte";
  import * as DropdownMenu from "./ui/dropdown-menu";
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
    usage,
  }: {
    onhide: () => void;
    onmachines: (trigger: HTMLElement) => void;
    onswitcher: (trigger: HTMLElement) => void;
    onnavigate: () => void;
    usage?: SidebarUsageState;
  } = $props();

  const machine = $derived(hub.selected);
  const liveUsage = $derived.by(() =>
    buildSidebarUsageState(
      hub.machines,
      hub.allMachines,
      hub.selected,
      acp.usageSources(hub.machines),
    ),
  );
  const effectiveUsage = $derived(usage ?? liveUsage);
  const hasUsageCountdown = $derived(
    Boolean(
      effectiveUsage?.providers?.some((provider) =>
        provider.windows.some((win) => win.resetsAt != null && Number.isFinite(win.resetsAt)),
      ),
    ),
  );
  const inThreadView = $derived(
    !!(view.session || view.newThread || view.acpSession || view.newAcp),
  );
  let now = $state(Date.now());
  $effect(() => {
    if (!inThreadView && !hasUsageCountdown) return;
    now = Date.now();
    const timer = setInterval(() => (now = Date.now()), 60_000);
    return () => clearInterval(timer);
  });

  type UnifiedRow = {
    key: string;
    stateId: string;
    owner: Machine;
    thread: Listed;
    backend: { kind: "mekugi" | "agy" | "gemini" | "acp"; label: string };
    acp?: AcpListedRow;
  };

  const threads = $derived.by((): UnifiedRow[] => {
    const scopeMachines = hub.allMachines ? hub.machines : machine ? [machine] : [];
    const nativeRows: UnifiedRow[] = hub.threads.map((row) => ({
      key: row.key,
      stateId: row.thread.id,
      owner: row.owner,
      thread: row.thread,
      backend: { kind: "mekugi", label: "Mekugi" },
    }));
    const acpRows: UnifiedRow[] = acp.listedRows(scopeMachines).map((row) => ({
      key: row.key,
      stateId: row.stateId,
      owner: row.owner,
      thread: row.thread,
      backend: { kind: row.agentKind, label: row.agentLabel },
      acp: row,
    }));
    if (!acpRows.length) return nativeRows;
    const all = nativeRows.concat(acpRows);
    const pinned: UnifiedRow[] = [];
    const others: UnifiedRow[] = [];
    for (const item of all) {
      (hub.isPinned(item.owner.id, item.stateId, item.acp?.pinned) ? pinned : others).push(item);
    }
    const byUpdate = (a: UnifiedRow, b: UnifiedRow) =>
      (b.thread.updated ?? b.thread.started ?? 0) - (a.thread.updated ?? a.thread.started ?? 0);
    pinned.sort(byUpdate);
    others.sort(byUpdate);
    return pinned.concat(others);
  });
  let provider = $state<string>("all");
  const providers = $derived.by(() => {
    const map = new Map<string, { id: string; label: string; count: number }>();
    for (const item of threads) {
      const id = item.acp ? `acp:${item.acp.agentId}` : "mekugi";
      const label = item.acp ? item.acp.agentLabel : "Mekugi";
      const existing = map.get(id);
      if (existing) existing.count += 1;
      else map.set(id, { id, label, count: 1 });
    }
    return [...map.values()];
  });
  $effect(() => {
    if (provider !== "all" && !providers.some((p) => p.id === provider)) {
      provider = "all";
    }
  });
  const filteredThreads = $derived(
    provider === "all"
      ? threads
      : threads.filter((item) =>
          provider === "mekugi" ? !item.acp : `acp:${item.acp?.agentId}` === provider,
        ),
  );
  const SIDEBAR_PAGE_SIZE = 50;
  let visibleLimit = $state(SIDEBAR_PAGE_SIZE);
  $effect(() => {
    void machine?.id;
    void hub.allMachines;
    void provider;
    visibleLimit = SIDEBAR_PAGE_SIZE;
  });

  const visibleThreads = $derived.by((): UnifiedRow[] => {
    if (filteredThreads.length <= visibleLimit) return filteredThreads;
    const slice = filteredThreads.slice(0, visibleLimit);
    const active = filteredThreads.find((item) =>
      item.acp
        ? machine === item.owner &&
          view.acpAgent === item.acp.agentId &&
          view.acpSession === item.acp.sessionId
        : machine === item.owner && view.session === item.thread.id && !view.acpAgent,
    );
    if (active && !slice.includes(active)) slice.push(active);
    return slice;
  });
  const hasMoreThreads = $derived(visibleThreads.length < filteredThreads.length);
  function onSidebarScroll(event: Event & { currentTarget: HTMLElement }) {
    if (!inThreadView || !hasMoreThreads) return;
    const el = event.currentTarget;
    if (el.scrollHeight - el.scrollTop - el.clientHeight < 240) {
      visibleLimit = Math.min(filteredThreads.length, visibleLimit + SIDEBAR_PAGE_SIZE);
    }
  }

  const projects = $derived(
    projectLabels(
      (inThreadView ? visibleThreads : threads).map(({ thread, owner }) => ({
        workspace: thread.workspace,
        machine: hub.ambiguous(owner) ? owner.label + " · " + owner.endpoint : owner.label,
      })),
      inThreadView ? "thread" : "workspace",
    ),
  );
  const workspaces = $derived(
    inThreadView ? [] : workspaceGroups(threads.map((row) => row.thread)),
  );
  const expandedWorkspaces = new SvelteSet<string>();
  let actionError = $state<string>();
  let pendingDelete = $state<{
    owner: Machine;
    thread: Listed;
    acp?: AcpListedRow;
    pending?: boolean;
    error?: string;
  }>();
  async function confirmDelete() {
    if (!pendingDelete || pendingDelete.pending) return;
    const target = pendingDelete;
    pendingDelete = { ...target, pending: true, error: undefined };
    const error = target.acp
      ? await acp
          .forMachine(target.owner.id)
          ?.closeSession(target.acp.agentId, target.acp.sessionId)
      : await hub.deleteThread(target.owner, target.thread.id);
    if (pendingDelete?.owner === target.owner && pendingDelete?.thread.id === target.thread.id) {
      if (error) pendingDelete = { ...target, pending: false, error };
      else pendingDelete = undefined;
    }
  }
  function toggleWorkspace(path: string) {
    if (expandedWorkspaces.has(path)) {
      expandedWorkspaces.delete(path);
    } else {
      expandedWorkspaces.add(path);
    }
  }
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
        {#if providers.length > 1}
          {@const activeProvider = providers.find((item) => item.id === provider)}
          <DropdownMenu.Root>
            <DropdownMenu.Trigger>
              {#snippet child({ props })}
                <button
                  {...props}
                  type="button"
                  class="relative inline-flex size-8 items-center justify-center rounded-control transition-colors hover:bg-hover hover:text-ink {provider !==
                  'all'
                    ? 'text-accent'
                    : 'text-muted'}"
                  aria-label={activeProvider
                    ? `Filter threads (${activeProvider.label})`
                    : "Filter threads by provider"}
                  title={activeProvider
                    ? `Filter: ${activeProvider.label}`
                    : "Filter threads by provider"}
                >
                  <ListFilter size="1rem" strokeWidth={1.75} aria-hidden="true" />
                  {#if provider !== "all"}
                    <span
                      class="absolute top-1.5 right-1.5 size-1.5 rounded-full bg-accent"
                      aria-hidden="true"
                    ></span>
                  {/if}
                </button>
              {/snippet}
            </DropdownMenu.Trigger>
            <DropdownMenu.Content align="end" sideOffset={4} collisionPadding={8} class="w-40">
              <DropdownMenu.Item class="gap-2" onSelect={() => (provider = "all")}>
                <span class="flex-1">All</span>
                {#if provider === "all"}
                  <Check size="0.875rem" strokeWidth={2} aria-hidden="true" class="text-accent" />
                {/if}
              </DropdownMenu.Item>
              {#each providers as item (item.id)}
                <DropdownMenu.Item class="gap-2" onSelect={() => (provider = item.id)}>
                  <span class="flex-1">{item.label}</span>
                  {#if provider === item.id}
                    <Check size="0.875rem" strokeWidth={2} aria-hidden="true" class="text-accent" />
                  {/if}
                </DropdownMenu.Item>
              {/each}
            </DropdownMenu.Content>
          </DropdownMenu.Root>
        {/if}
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
    {#if hub.allMachines || machine?.connection === "open"}
      <button
        type="button"
        class="{row} navigation-row min-h-9 text-body text-(--mk-ink)"
        aria-current={view.newThread || view.newAcp ? "page" : undefined}
        title={machine ? `New thread on ${machine.label}` : "New thread"}
        onclick={() => {
          if (hub.allMachines) hub.composeFromFleet();
          else if (machine) compose(machine.id);
          onnavigate();
        }}
      >
        <SquarePen size="1.0625rem" strokeWidth={1.65} aria-hidden="true" class="text-muted" />
        <span>New thread</span>
      </button>
    {/if}
    {#if machine || hub.allMachines}
      {@const scope = hub.allMachines ? "all machines" : (machine?.label ?? "machine")}
      <button
        type="button"
        class="{row} navigation-row min-h-9 text-body text-(--mk-ink)"
        aria-current={!inThreadView ? "page" : undefined}
        aria-label="Threads on {scope}"
        title="View all threads on {scope}"
        onclick={() => {
          select(hub.allMachines ? undefined : machine?.id);
          onnavigate();
        }}
      >
        <MessagesSquare size="1.0625rem" strokeWidth={1.65} aria-hidden="true" class="text-muted" />
        <span>Threads</span>
      </button>
    {/if}
  </div>
  <div
    class="relative mt-2 -mx-2 min-h-0 flex-1 overflow-y-auto overscroll-contain px-2 pb-3"
    onscroll={onSidebarScroll}
  >
    {#if machine || hub.allMachines}
      {#if machine && inThreadView}
        {#if hub.allMachines}
          {#if !threads.length}<p class={heading}>No open threads</p>{/if}
        {:else if machine.listError && machine.connection === "open"}
          <button
            type="button"
            class="{row} min-h-8 text-small text-negative hover:bg-active/55"
            onclick={() => machine.refreshThreads()}>List failed · Retry</button
          >
        {:else if machine.connection !== "open" && threads.length}
          <p class={heading}>Last known threads</p>
        {:else if !threads.length && machine.connection === "open"}
          {#if machine.refreshing}
            <Skeleton class="mx-2.5 h-7" aria-label="Loading threads" />
          {:else}
            <p class={heading}>No open threads</p>
          {/if}
        {/if}
        <ul class="grid gap-1">
          {#each visibleThreads as row (row.key)}
            {@const { owner, thread, stateId, backend, acp: acpRow } = row}
            {@const current = acpRow
              ? machine === owner &&
                view.acpAgent === acpRow.agentId &&
                view.acpSession === acpRow.sessionId
              : machine === owner && view.session === thread.id && !view.acpAgent}
            {@const href = acpRow
              ? acp.isOpen(owner.id)
                ? acp.sessionLink(owner.id, acpRow.agentId, acpRow.sessionId)
                : undefined
              : owner.connection === "open"
                ? hub.threadLink(row)
                : undefined}
            <li class="min-w-0">
              <ThreadCard
                {thread}
                {backend}
                {now}
                wakeAt={acpRow ? undefined : owner.wakeups[thread.id]}
                pinned={hub.isPinned(owner.id, stateId, acpRow?.pinned)}
                unread={hub.isUnread(owner.id, thread)}
                onnavigate={() => {
                  if (acpRow) acp.focusSession(owner.id, acpRow.agentId, acpRow.sessionId, thread);
                  else hub.focusThread(owner.id, thread.id, thread);
                  onnavigate();
                }}
                onpin={() => void hub.togglePin(owner.id, stateId, acpRow?.pinned)}
                onarchive={acpRow
                  ? () => {
                      actionError = undefined;
                      void hub.archiveAcpThread(owner.id, stateId, true);
                    }
                  : () => {
                      actionError = undefined;
                      void hub.archiveThread(owner, thread.id).then((error) => {
                        if (error) actionError = error;
                      });
                    }}
                ondelete={acpRow && !acpRow.canClose
                  ? undefined
                  : () => {
                      actionError = undefined;
                      pendingDelete = { owner, thread, acp: acpRow };
                    }}
                machine={hub.ambiguous(owner) ? owner.label + " · " + owner.endpoint : owner.label}
                project={thread.workspace ? projects.get(thread.workspace) : undefined}
                {current}
                {href}
              />
            </li>
          {/each}
        </ul>
        {#if hasMoreThreads}
          <button
            type="button"
            class="{row} mt-1 min-h-8 justify-center text-small text-muted hover:bg-active/55 hover:text-ink"
            onclick={() =>
              (visibleLimit = Math.min(threads.length, visibleLimit + SIDEBAR_PAGE_SIZE))}
          >
            Show more ({filteredThreads.length - visibleThreads.length} remaining)
          </button>
        {/if}
      {:else if workspaces.length}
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
            class="text-small text-muted tabular-nums">{threads.length}</span
          >
        </button>
        {#each workspaces as group, index (group.path)}
          {@const label = projects.get(group.path) || group.path}
          {#if group.worktrees.length}
            {@const open = expandedWorkspaces.has(group.path)}
            {@const groupId = `workspace-worktrees-${index}`}
            {@const worktreeCount = group.worktrees.length}
            {@const worktreeWord = worktreeCount === 1 ? "worktree" : "worktrees"}
            <div
              class="navigation-row flex min-h-8 w-full min-w-0 items-center rounded-control text-body text-muted transition-colors hover:text-ink has-[>[aria-pressed=true]]:font-semibold has-[>[aria-pressed=true]]:text-ink"
            >
              <button
                type="button"
                class="flex min-h-8 min-w-0 flex-1 items-center gap-2.5 rounded-control pl-2.5 pr-1 text-left max-sm:min-h-11 pointer-coarse:min-h-11"
                aria-pressed={view.workspace === group.path}
                title={group.path}
                onclick={() => {
                  view.workspace = group.path;
                  onnavigate();
                }}
              >
                <span class="shrink-0 text-muted"><Icon name="folder" /></span>
                <span class="min-w-0 flex-1 truncate"><Path path={label} title={group.path} /></span
                >
              </button>
              <button
                type="button"
                class="inline-flex min-h-7 shrink-0 items-center gap-0.5 rounded-control px-1.5 text-small font-normal text-muted transition-colors hover:bg-active/60 hover:text-ink max-sm:min-h-11 max-sm:px-2.5 pointer-coarse:min-h-11"
                aria-expanded={open}
                aria-controls={groupId}
                aria-label="{open ? 'Hide' : 'Show'} {worktreeCount} {worktreeWord} for {label}"
                title="{open ? 'Hide' : 'Show'} {worktreeCount} {worktreeWord}"
                onclick={() => toggleWorkspace(group.path)}
              >
                <ChevronRight
                  size="0.875rem"
                  strokeWidth={1.75}
                  aria-hidden="true"
                  class={open ? "rotate-90 transition-transform" : "transition-transform"}
                />
                <span class="tabular-nums">{worktreeCount}</span>
              </button>
              <span class="shrink-0 pr-2.5 pl-1 text-small font-normal text-muted tabular-nums"
                >{group.count}</span
              >
            </div>
            {#if open}
              <ul id={groupId} class="ml-4 grid border-l border-rule pl-2">
                {#each group.worktrees as worktree (worktree.path)}
                  <li class="min-w-0">
                    <button
                      type="button"
                      class="{row} {listRow}"
                      aria-pressed={view.workspace === worktree.path}
                      title={worktree.path}
                      onclick={() => {
                        view.workspace = worktree.path;
                        onnavigate();
                      }}
                    >
                      <span class="shrink-0 text-muted"
                        ><GitBranch size="0.875rem" strokeWidth={1.65} aria-hidden="true" /></span
                      >
                      <span class="min-w-0 flex-1 truncate"
                        ><Path path={worktree.label} title={worktree.path} /></span
                      >
                      <span class="text-small text-muted tabular-nums">{worktree.count}</span>
                    </button>
                  </li>
                {/each}
              </ul>
            {/if}
          {:else}
            <button
              type="button"
              class="{row} {listRow}"
              aria-pressed={view.workspace === group.path}
              title={group.path}
              onclick={() => {
                view.workspace = group.path;
                onnavigate();
              }}
            >
              <span class="shrink-0 text-muted"><Icon name="folder" /></span>
              <span class="min-w-0 flex-1 truncate"><Path path={label} title={group.path} /></span>
              <span class="text-small text-muted tabular-nums">{group.count}</span>
            </button>
          {/if}
        {/each}
      {/if}
    {/if}
  </div>
  {#if effectiveUsage}
    <SidebarUsage usage={effectiveUsage} {now} />
  {/if}
  <div
    class={[
      "navigation-divider -mx-2 flex max-h-[30%] shrink-0 items-center gap-1 border-t px-2 py-2 text-muted",
      !effectiveUsage && "mt-2",
    ]}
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
  {#if actionError}
    <p role="alert" class="px-2.5 py-1 text-small text-negative">{actionError}</p>
  {/if}
  {#if hub.threadStorageError}
    <p role="alert" class="px-2.5 py-1 text-small text-negative">{hub.threadStorageError}</p>
  {/if}
  {#if appearance.storageError}<p role="status" class="py-1 px-2.5 text-small text-muted">
      {appearance.storageError}
    </p>{/if}
</nav>

{#if pendingDelete}
  <Dialog
    title="Delete this thread?"
    onclose={() => {
      if (!pendingDelete?.pending) pendingDelete = undefined;
    }}
  >
    <p class="mb-2 font-medium wrap-anywhere">{threadName(pendingDelete.thread)}</p>
    <p>
      This permanently deletes this thread and any spawned child threads or subagents. This cannot
      be undone.
    </p>
    {#if pendingDelete.error}
      <p role="alert" class="mt-2 text-small text-negative">{pendingDelete.error}</p>
    {/if}
    <div class="mt-4 flex justify-end gap-2">
      <Button
        variant="quiet"
        data-initial-focus
        disabled={pendingDelete.pending}
        onclick={() => (pendingDelete = undefined)}>Cancel</Button
      >
      <Button variant="danger" disabled={pendingDelete.pending} onclick={confirmDelete}
        >{pendingDelete.pending ? "Deleting…" : "Delete"}</Button
      >
    </div>
  </Dialog>
{/if}

<style>
  .navigation-crown {
    background: var(--mk-wash);
  }
</style>
