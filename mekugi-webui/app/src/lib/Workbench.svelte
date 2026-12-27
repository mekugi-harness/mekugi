<script lang="ts">
  import Archive from "@lucide/svelte/icons/archive";
  import EllipsisVertical from "@lucide/svelte/icons/ellipsis-vertical";
  import Pin from "@lucide/svelte/icons/pin";
  import PinOff from "@lucide/svelte/icons/pin-off";
  import Trash2 from "@lucide/svelte/icons/trash-2";
  import AgyMark from "./AgyMark.svelte";
  import AutoPage from "./AutoPage.svelte";
  import { acp, type AcpListedRow } from "./acp.svelte";
  import { basename, date, statusText } from "./format";
  import { hub, type Machine } from "./hub.svelte";
  import { activity, activityCounts, matchesWorkspace, threadName } from "./listings";
  import Mark from "./Mark.svelte";
  import Path from "./Path.svelte";
  import type { Listed } from "./protocol";
  import Alert from "./ui/Alert.svelte";
  import { Badge } from "./ui/badge";
  import Button from "./ui/Button.svelte";
  import Dialog from "./ui/Dialog.svelte";
  import Dot from "./ui/Dot.svelte";
  import * as DropdownMenu from "./ui/dropdown-menu";
  import Icon from "./ui/Icon.svelte";
  import { Input } from "./ui/input";
  import { Skeleton } from "./ui/skeleton";
  import { compose, view } from "./view.svelte";

  let {
    machine,
    sidebar,
    onsidebar,
    onmachines,
  }: {
    machine: Machine | undefined;
    sidebar: boolean;
    onsidebar: () => void;
    onmachines: (trigger: HTMLElement, focus?: Machine) => void;
  } = $props();

  let shown = $state(100);
  let query = $state("");
  let filter = $state<"all" | "attention" | "working">("all");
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
  const label = $derived(machine?.label ?? "All machines");
  const targets = $derived(machine ? [machine] : hub.machines);
  const refreshing = $derived(targets.some((target) => target.refreshing));
  type WorkbenchRow = {
    key: string;
    owner: Machine;
    thread: Listed;
    acp?: AcpListedRow;
  };
  const threads = $derived.by((): WorkbenchRow[] => {
    const nativeRows: WorkbenchRow[] = hub.threads.map((row) => ({
      key: row.key,
      owner: row.owner,
      thread: row.thread,
    }));
    const acpRows: WorkbenchRow[] = acp.listedRows(targets).map((row) => ({
      key: row.key,
      owner: row.owner,
      thread: row.thread,
      acp: row,
    }));
    if (!acpRows.length) return nativeRows;
    const all = nativeRows.concat(acpRows);
    const pinned: WorkbenchRow[] = [];
    const others: WorkbenchRow[] = [];
    for (const item of all) {
      const stateId = item.acp ? item.acp.stateId : item.thread.id;
      (hub.isPinned(item.owner.id, stateId, item.acp?.pinned) ? pinned : others).push(item);
    }
    const byUpdate = (a: WorkbenchRow, b: WorkbenchRow) =>
      (b.thread.updated ?? b.thread.started ?? 0) - (a.thread.updated ?? a.thread.started ?? 0);
    pinned.sort(byUpdate);
    others.sort(byUpdate);
    return pinned.concat(others);
  });
  let provider = $state<string>("all");
  const providerScoped = $derived(
    view.workspace
      ? threads.filter(({ thread }) => matchesWorkspace(thread.workspace, view.workspace!))
      : threads,
  );
  const providers = $derived.by(() => {
    const countsByKey = new Map<string, { id: string; label: string; count: number }>();
    for (const row of providerScoped) {
      const id = row.acp ? `acp:${row.acp.agentId}` : "mekugi";
      const providerLabel = row.acp ? row.acp.agentLabel : "Mekugi";
      const existing = countsByKey.get(id);
      if (existing) existing.count += 1;
      else countsByKey.set(id, { id, label: providerLabel, count: 1 });
    }
    return [...countsByKey.values()];
  });
  $effect(() => {
    if (provider !== "all" && !providers.some((p) => p.id === provider)) {
      provider = "all";
    }
  });
  const scoped = $derived(
    provider === "all"
      ? providerScoped
      : providerScoped.filter((row) =>
          provider === "mekugi" ? !row.acp : `acp:${row.acp?.agentId}` === provider,
        ),
  );
  const counts = $derived(activityCounts(scoped.map((row) => row.thread)));
  const filters = $derived([
    { id: "all", icon: "grid", label: "All threads", count: scoped.length },
    { id: "working", icon: "activity", label: "Working", count: counts.working },
    { id: "attention", icon: "bell", label: "Needs attention", count: counts.attention },
  ] as const);
  const results = $derived.by(() => {
    const term = query.trim().toLowerCase();
    return scoped.filter(
      ({ thread: s, owner, acp: acpRow }) =>
        (filter === "all" || filter === activity(s)) &&
        (!term ||
          [
            threadName(s),
            machine ? undefined : owner.label,
            acpRow?.agentLabel,
            acpRow?.agentKind,
            s.description,
            s.workspace,
            s.id,
            statusText(s.status),
          ].some((value) => value?.toLowerCase().includes(term))),
    );
  });
  const columns =
    "grid grid-cols-[minmax(0,1fr)_minmax(9rem,0.5fr)_7.5rem] items-center gap-4 max-[1080px]:grid-cols-[minmax(0,1fr)_7.5rem] max-sm:grid-cols-1 max-sm:gap-2";
</script>

<main
  class="min-h-0 flex-1 scroll-pt-28 overflow-y-auto overscroll-contain pt-safe pb-safe"
  aria-labelledby="machine-heading"
>
  <div class="mx-auto max-w-[65rem] px-10 pt-5 pb-10 max-lg:px-6 max-sm:px-4 max-sm:pt-0">
    <header
      class="sticky top-0 z-10 -mb-3 flex flex-wrap items-center gap-3 bg-surface py-3 max-sm:gap-x-1 max-sm:gap-y-2"
    >
      {#if !sidebar}
        <Button variant="quiet" icon="sidebar" label="Show sidebar" onclick={onsidebar} />
      {/if}
      <div class="min-w-0 flex-1">
        <div class="flex items-center gap-3 max-sm:flex-col max-sm:items-start max-sm:gap-0.5">
          <h1
            id="machine-heading"
            class="max-w-full truncate text-heading font-semibold tracking-[-0.025em] max-sm:text-lg max-sm:leading-6"
            title={label}
          >
            {label}
          </h1>
          {#if machine}
            {@const connection = machine.state}
            <span
              class={[
                "inline-flex items-center gap-1.5 text-small font-medium",
                machine.connection === "open"
                  ? "text-muted"
                  : connection.tone === "alert"
                    ? "text-negative"
                    : "text-working-ink",
              ]}
            >
              <Dot tone={connection.tone || "idle"} size={6} />{connection.text}
            </span>
          {:else}
            <span class="text-small text-muted">
              {hub.connectedCount} of {targets.length} connected
            </span>
          {/if}
        </div>
        {#if machine}
          <p class="mt-0.5 truncate text-small text-muted max-sm:hidden" title={machine.endpoint}>
            {machine.endpoint}
          </p>
        {/if}
      </div>
      {#if !machine}
        <Button variant="primary" icon="plus" size="lg" onclick={() => hub.composeFromFleet()}>
          New<span class="max-sm:sr-only">thread</span>
        </Button>
      {:else if machine.connection === "open"}
        <Button
          variant="quiet"
          icon="restart"
          label="Refresh threads on {label}"
          tooltip
          disabled={machine.refreshing}
          onclick={() => machine.refreshThreads()}
        />
        <Button
          variant="primary"
          icon="plus"
          size="lg"
          title="New thread on {label}"
          onclick={() => compose(machine.id)}
        >
          New<span class="max-sm:sr-only">thread</span>
        </Button>
      {/if}
      {#if machine}
        <p class="w-full truncate pl-12 text-small text-muted sm:hidden">
          {machine.endpoint}
        </p>
      {/if}
    </header>

    {#each targets as target (target.id)}
      {#if target.connection !== "open"}
        <section
          class="mt-8 flex flex-wrap items-center gap-4 rounded-card bg-raised p-5"
          aria-live="polite"
        >
          <span class="text-muted"><Icon name="server" size={24} /></span>
          <div class="min-w-0 flex-1 basis-64">
            <h2 class="font-semibold">
              {#if !machine}
                {target.label} ·
              {/if}
              {target.connection === "connecting"
                ? "Connecting to " + target.label
                : target.connection === "reconnecting"
                  ? "Restoring the connection"
                  : "Connection unavailable"}
            </h2>
            <p class="mt-1 text-muted">
              {#if target.connection === "required"}
                The connector rejected the saved token. Replace it to reconnect.
              {:else if target.connection === "incompatible"}
                The connector and this browser use different protocol versions.
              {:else if target.connection === "lost"}
                Check the connector address and allowed origin. Mekugi will keep trying.
              {:else if target.connection === "disconnected"}
                The session server disconnected. Check that it’s running, then retry.
              {:else}
                Waiting for the connector to respond…
              {/if}
            </p>
          </div>
          {#if target.connection === "required"}
            <Button onclick={(event) => onmachines(event.currentTarget, target)}>
              Replace token
            </Button>
          {:else if target.connection !== "connecting" && target.connection !== "reconnecting"}
            <Button variant="quiet" onclick={(event) => onmachines(event.currentTarget)}>
              Manage machines
            </Button>
            <Button variant="primary" icon="restart" onclick={() => target.retry()}>
              Retry now
            </Button>
          {/if}
        </section>
      {:else if target.listError}
        <div class="mt-6 flex items-center gap-3">
          <Alert>
            Couldn’t load all threads on {target.label}. Any listed threads may be out of date.
          </Alert>
          <Button disabled={target.refreshing} onclick={() => target.refreshThreads()}>
            Retry
          </Button>
        </div>
      {/if}
    {/each}
    {#if machine && machine.connection !== "open" && threads.length}
      <h2 class="mt-8 text-base font-semibold">Last known threads</h2>
      <p class="mt-1 text-muted">Activity may have changed since the connection closed.</p>
    {/if}
    {#if threads.length}
      {#if view.workspace}
        <div class="mt-5 flex min-w-0 items-center gap-2 text-muted">
          <Icon name="folder" /><Path path={view.workspace} />
          <Button
            variant="quiet"
            icon="close"
            label="Clear workspace filter"
            tooltip
            onclick={() => (view.workspace = undefined)}
          />
        </div>
      {/if}
      <div
        class="mt-5 flex flex-wrap items-center justify-between gap-x-4 gap-y-3 border-b border-rule"
      >
        <div
          class="flex flex-wrap items-center gap-6 max-sm:w-full max-sm:justify-between max-sm:gap-1"
          role="group"
          aria-label="Filter by activity"
        >
          {#each filters as { id, icon, label, count }}
            <button
              type="button"
              class="flex min-h-12 items-center gap-2 border-b-2 border-transparent font-medium whitespace-nowrap text-muted hover:text-ink aria-pressed:border-accent aria-pressed:text-ink max-sm:gap-1 max-sm:text-small"
              aria-pressed={filter === id}
              onclick={() => (filter = id)}
            >
              <Icon name={icon} size={14} />
              {label}
              <span
                class={[
                  "rounded-chip px-1.5 py-px text-small tabular-nums max-sm:px-1",
                  id === "attention" && count ? "bg-working-tint text-working-ink" : "text-muted",
                ]}
              >
                {count}
              </span>
            </button>
          {/each}
        </div>
        <div class="relative mb-2 w-60 max-sm:order-first max-sm:mb-0 max-sm:w-full">
          <span class="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted">
            <Icon name="search" />
          </span>
          <Input
            type="search"
            class="pl-9"
            aria-label="Filter threads on {label}"
            placeholder="Filter threads…"
            bind:value={query}
          />
        </div>
      </div>
      {#if providers.length > 1}
        <div
          class="mt-3 flex flex-wrap items-center gap-1.5"
          role="group"
          aria-label="Filter by provider"
        >
          <button
            type="button"
            class="inline-flex items-center gap-1.5 rounded-chip border px-2.5 py-1 text-small font-medium transition-colors aria-pressed:border-accent aria-pressed:bg-accent/10 aria-pressed:text-ink border-rule text-muted hover:text-ink"
            aria-pressed={provider === "all"}
            onclick={() => (provider = "all")}
          >
            All <span class="tabular-nums opacity-70">{providerScoped.length}</span>
          </button>
          {#each providers as item (item.id)}
            <button
              type="button"
              class="inline-flex items-center gap-1.5 rounded-chip border px-2.5 py-1 text-small font-medium transition-colors aria-pressed:border-accent aria-pressed:bg-accent/10 aria-pressed:text-ink border-rule text-muted hover:text-ink"
              aria-pressed={provider === item.id}
              onclick={() => (provider = item.id)}
            >
              {item.label} <span class="tabular-nums opacity-70">{item.count}</span>
            </button>
          {/each}
        </div>
      {/if}
      {#if actionError}
        <Alert class="mt-3">{actionError}</Alert>
      {/if}
      <div
        class="flex items-center gap-1 pr-1.5 text-small font-medium text-muted max-sm:hidden"
        aria-hidden="true"
      >
        <div class="{columns} min-w-0 flex-1 px-3 py-3">
          <span class="pl-7">Thread</span><span class="max-[1080px]:hidden">Workspace</span><span
            class="text-right"
          >
            Started
          </span>
        </div>
        <span class="w-8 shrink-0"></span>
      </div>
      <ul aria-label="Threads on {label}" aria-busy={refreshing}>
        {#each results.slice(0, shown) as row (row.key)}
          {@const { owner, thread, acp: acpRow } = row}
          {@const stateId = acpRow ? acpRow.stateId : thread.id}
          {@const pinned = hub.isPinned(owner.id, stateId, acpRow?.pinned)}
          {@const status = statusText(thread.status)}
          {@const state = activity(thread)}
          {@const name = threadName(thread)}
          {@const badge = thread.status.alert
            ? status.replace(/^:\s*/, "") || "Failed"
            : state === "idle" && !status
              ? "Not loaded"
              : null}
          {@const statusLabel =
            badge ?? (status || (state === "working" ? "Working" : "Needs attention"))}
          {@const href = acpRow
            ? acp.isOpen(owner.id)
              ? acp.sessionLink(owner.id, acpRow.agentId, acpRow.sessionId)
              : undefined
            : owner.connection === "open"
              ? hub.threadLink(row)
              : undefined}
          {@const canArchive = !acpRow && !!href}
          {@const canDelete = (!acpRow || acpRow.canClose) && !!href}
          <li class="group flex items-center gap-1 rounded-card has-[a[href]]:hover:bg-raised">
            <a
              class="{columns} min-h-12 min-w-0 flex-1 rounded-card px-3 py-2.5 no-underline max-sm:px-1"
              {href}
              onclick={(event) => {
                if (href && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey) {
                  if (acpRow) acp.focusSession(owner.id, acpRow.agentId, acpRow.sessionId, thread);
                  else hub.focusThread(owner.id, thread.id, thread);
                }
              }}
              title={[name, acpRow?.agentLabel, thread.workspace, statusLabel]
                .filter(Boolean)
                .join("\n")}
            >
              <span
                class="grid min-w-0 grid-cols-[1.25rem_minmax(0,1fr)] items-center gap-x-2 gap-y-1"
              >
                <span class="flex size-5 items-center justify-center" aria-hidden="true">
                  {#if thread.status.alert}
                    <Dot tone="alert" />
                  {:else if state === "attention"}
                    <span
                      class="flex size-5 items-center justify-center rounded-chip bg-working-tint text-working-ink"
                    >
                      <Icon name="bell" size={13} />
                    </span>
                  {:else if state === "working"}
                    <span class="text-accent-ink"><Icon name="activity" size={15} /></span>
                  {:else if acpRow}
                    <AgyMark size={15} kind={acpRow.agentKind} class="text-muted" />
                  {:else}
                    <Mark size={15} />
                  {/if}
                </span>
                <span class="flex min-w-0 items-center gap-2">
                  <span class="truncate font-medium leading-5">{name}</span>
                  {#if pinned}
                    <Pin aria-hidden="true" class="size-3.5 shrink-0 text-muted" />
                  {/if}
                  {#if badge}
                    <Badge
                      variant={thread.status.alert ? "destructive" : "quiet"}
                      size="chrome"
                      class="max-w-[45%]"
                    >
                      <span class="truncate">{badge}</span>
                    </Badge>
                  {:else}
                    <span class="sr-only">{statusLabel}</span>
                  {/if}
                </span>
                {#if !machine}
                  <span class="col-start-2 truncate text-small text-muted">
                    {owner.label}{#if hub.ambiguous(owner)}
                      · {owner.endpoint}
                    {/if}{#if owner.connection !== "open"}
                      · {owner.state.text}
                    {/if}
                  </span>
                {/if}
                {#if thread.workspace}
                  <span
                    class="col-start-2 hidden truncate text-small text-muted max-[1080px]:block"
                  >
                    <Path path={basename(thread.workspace)} title={thread.workspace} />
                  </span>
                {/if}
              </span>
              <span
                class="flex min-w-0 items-center gap-2 text-small text-muted max-[1080px]:hidden"
              >
                {#if thread.workspace}
                  <span class="shrink-0"><Icon name="folder" size={15} /></span><Path
                    path={basename(thread.workspace)}
                    title={thread.workspace}
                  />
                {:else}
                  —
                {/if}
              </span>
              <span class="text-right text-small text-muted tabular-nums max-sm:hidden">
                {(acpRow ? (thread.started ?? thread.updated) : thread.started)
                  ? date((acpRow ? (thread.started ?? thread.updated) : thread.started)!)
                  : "—"}
              </span>
            </a>
            <div class="shrink-0 pr-1.5 max-sm:pr-0">
              <DropdownMenu.Root>
                <DropdownMenu.Trigger>
                  {#snippet child({ props })}
                    <button
                      type="button"
                      {...props}
                      class="inline-flex size-8 items-center justify-center rounded-control text-muted opacity-70 transition-colors hover:bg-active hover:text-ink hover:opacity-100 group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100 aria-expanded:bg-active aria-expanded:text-ink aria-expanded:opacity-100 max-sm:size-11 pointer-coarse:size-11"
                      aria-label="Thread actions for {name}"
                      title="More actions"
                    >
                      <EllipsisVertical size="0.9375rem" strokeWidth={1.75} aria-hidden="true" />
                    </button>
                  {/snippet}
                </DropdownMenu.Trigger>
                <DropdownMenu.Content align="end" sideOffset={4} collisionPadding={8} class="w-40">
                  <DropdownMenu.Item
                    class="gap-2"
                    onSelect={() => {
                      actionError = undefined;
                      void hub.togglePin(owner.id, stateId, acpRow?.pinned);
                    }}
                  >
                    {#if pinned}
                      <PinOff size="0.875rem" strokeWidth={1.65} aria-hidden="true" />
                      <span>Unpin</span>
                    {:else}
                      <Pin size="0.875rem" strokeWidth={1.65} aria-hidden="true" />
                      <span>Pin</span>
                    {/if}
                  </DropdownMenu.Item>
                  {#if canArchive}
                    <DropdownMenu.Item
                      class="gap-2"
                      onSelect={() => {
                        actionError = undefined;
                        void hub.archiveThread(owner, thread.id).then((error) => {
                          if (error) actionError = error;
                        });
                      }}
                    >
                      <Archive size="0.875rem" strokeWidth={1.65} aria-hidden="true" />
                      <span>Archive</span>
                    </DropdownMenu.Item>
                  {/if}
                  {#if canDelete}
                    <DropdownMenu.Separator />
                    <DropdownMenu.Item
                      class="gap-2 text-negative data-[highlighted]:text-negative"
                      onSelect={() => {
                        actionError = undefined;
                        pendingDelete = { owner, thread, acp: acpRow };
                      }}
                    >
                      <Trash2 size="0.875rem" strokeWidth={1.65} aria-hidden="true" />
                      <span>Delete</span>
                    </DropdownMenu.Item>
                  {/if}
                </DropdownMenu.Content>
              </DropdownMenu.Root>
            </div>
          </li>
        {:else}
          <li class="grid justify-items-center gap-2 py-12 text-muted">
            No matching threads
            <Button
              onclick={() => {
                query = "";
                filter = "all";
                view.workspace = undefined;
              }}
            >
              Clear filters
            </Button>
          </li>
        {/each}
      </ul>
      {#if results.length > shown}
        <AutoPage cursor={String(shown)} onpage={() => (shown += 100)} />
      {/if}
    {:else if targets.some((target) => target.connection === "open" && !target.listError)}
      {#if refreshing}
        <Skeleton class="mt-10 h-10" aria-label="Loading threads" />
      {:else}
        <div class="grid justify-items-center gap-2 py-[16dvh] text-center text-muted">
          <Icon name="compose" size={26} />
          <h2 class="text-base font-medium text-ink">No open threads</h2>
          <p>Start a new thread{machine ? " on " + label : ""} to see it here.</p>
        </div>
      {/if}
    {/if}
  </div>
</main>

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
      <Alert class="mt-3">{pendingDelete.error}</Alert>
    {/if}
    <div class="mt-4 flex justify-end gap-2">
      <Button
        variant="quiet"
        data-initial-focus
        disabled={pendingDelete.pending}
        onclick={() => (pendingDelete = undefined)}
      >
        Cancel
      </Button>
      <Button variant="danger" disabled={pendingDelete.pending} onclick={confirmDelete}>
        {pendingDelete.pending ? "Deleting…" : "Delete"}
      </Button>
    </div>
  </Dialog>
{/if}
