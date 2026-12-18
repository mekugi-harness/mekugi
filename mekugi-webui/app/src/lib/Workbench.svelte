<script lang="ts">
  import AutoPage from "./AutoPage.svelte";
  import { basename, date, statusText } from "./format";
  import type { Machine } from "./hub.svelte";
  import { activity, activityCounts, threadName } from "./listings";
  import Path from "./Path.svelte";
  import { selectionHash } from "./transport";
  import Alert from "./ui/Alert.svelte";
  import { Badge } from "./ui/badge";
  import Button from "./ui/Button.svelte";
  import Dot from "./ui/Dot.svelte";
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
    machine: Machine;
    sidebar: boolean;
    onsidebar: () => void;
    onmachines: (trigger: HTMLElement, focus?: Machine) => void;
  } = $props();

  let shown = $state(100);
  let query = $state("");
  let filter = $state<"all" | "attention" | "working">("all");
  const online = $derived(machine.connection === "open");
  const connection = $derived(machine.state);
  const threads = $derived(machine.sessions ?? []);
  const scoped = $derived(
    view.workspace ? threads.filter((s) => s.workspace === view.workspace) : threads,
  );
  const counts = $derived(activityCounts(scoped));
  const filters = $derived([
    { id: "all", icon: "grid", label: "All threads", count: scoped.length },
    { id: "working", icon: "activity", label: "Working", count: counts.working },
    { id: "attention", icon: "bell", label: "Needs attention", count: counts.attention },
  ] as const);
  const results = $derived.by(() => {
    const term = query.trim().toLowerCase();
    return scoped.filter(
      (s) =>
        (filter === "all" || filter === activity(s)) &&
        (!term ||
          [threadName(s), s.description, s.workspace, s.id, statusText(s.status)].some((value) =>
            value?.toLowerCase().includes(term),
          )),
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
            title={machine.label}
          >
            {machine.label}
          </h1>
          <span
            class={[
              "inline-flex items-center gap-1.5 text-small font-medium",
              online
                ? "text-muted"
                : connection.tone === "alert"
                  ? "text-negative"
                  : "text-working-ink",
            ]}
          >
            <Dot tone={connection.tone || "idle"} size={6} />{connection.text}
          </span>
        </div>
        <p class="mt-0.5 truncate text-small text-muted max-sm:hidden" title={machine.endpoint}>
          {machine.endpoint}
        </p>
      </div>
      {#if online}
        <Button
          variant="quiet"
          icon="restart"
          label="Refresh threads on {machine.label}"
          tooltip
          disabled={machine.refreshing}
          onclick={() => machine.refreshThreads()}
        />
        <Button
          variant="primary"
          icon="plus"
          size="lg"
          title="New thread on {machine.label}"
          onclick={() => compose(machine.id)}>New<span class="max-sm:sr-only"> thread</span></Button
        >
      {/if}
      <p class="w-full truncate pl-12 text-small text-muted sm:hidden">
        {machine.endpoint}
      </p>
    </header>

    {#if !online}
      <section
        class="mt-8 flex flex-wrap items-center gap-4 rounded-card bg-raised p-5"
        aria-live="polite"
      >
        <span class="text-muted"><Icon name="server" size={24} /></span>
        <div class="min-w-0 flex-1 basis-64">
          <h2 class="font-semibold">
            {machine.connection === "connecting"
              ? "Connecting to " + machine.label
              : machine.connection === "reconnecting"
                ? "Restoring the connection"
                : "Connection unavailable"}
          </h2>
          <p class="mt-1 text-muted">
            {#if machine.connection === "required"}The connector rejected the saved token. Replace
              it to reconnect.
            {:else if machine.connection === "incompatible"}The connector and this browser use
              different protocol versions.
            {:else if machine.connection === "lost"}Check the connector address and allowed origin.
              Mekugi will keep trying.
            {:else if machine.connection === "disconnected"}The session server disconnected. Check
              that it’s running, then retry.
            {:else}Waiting for the connector to respond…{/if}
          </p>
        </div>
        {#if machine.connection === "required"}
          <Button onclick={(event) => onmachines(event.currentTarget, machine)}
            >Replace token</Button
          >
        {:else if machine.connection !== "connecting" && machine.connection !== "reconnecting"}
          <Button variant="quiet" onclick={(event) => onmachines(event.currentTarget)}
            >Manage machines</Button
          >
          <Button variant="primary" icon="restart" onclick={() => machine.retry()}>Retry now</Button
          >
        {/if}
      </section>
    {:else if machine.listError}
      <div class="mt-6 flex items-center gap-3">
        <Alert
          >Couldn’t load all threads on {machine.label}. Any listed threads may be out of date.</Alert
        >
        <Button disabled={machine.refreshing} onclick={() => machine.refreshThreads()}>Retry</Button
        >
      </div>
    {/if}

    {#if !online && threads.length}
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
                ]}>{count}</span
              >
            </button>
          {/each}
        </div>
        <div class="relative mb-2 w-60 max-sm:order-first max-sm:mb-0 max-sm:w-full">
          <span class="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted"
            ><Icon name="search" /></span
          >
          <Input
            type="search"
            class="pl-9"
            aria-label="Filter threads on {machine.label}"
            placeholder="Filter threads…"
            bind:value={query}
          />
        </div>
      </div>
      <div
        class="{columns} px-3 py-3 text-small font-medium text-muted max-sm:hidden"
        aria-hidden="true"
      >
        <span class="pl-7">Thread</span><span class="max-[1080px]:hidden">Workspace</span><span
          class="text-right">Started</span
        >
      </div>
      <ul aria-label="Threads on {machine.label}" aria-busy={machine.refreshing}>
        {#each results.slice(0, shown) as thread (thread.id)}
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
          <li>
            <a
              class="{columns} min-h-12 rounded-card px-3 py-2.5 no-underline [&[href]]:hover:bg-raised max-sm:px-1"
              href={online ? selectionHash({ machine: machine.id, session: thread.id }) : undefined}
              title={[name, thread.workspace, statusLabel].filter(Boolean).join("\n")}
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
                      ><Icon name="bell" size={13} /></span
                    >
                  {:else if state === "working"}
                    <span class="text-accent-ink"><Icon name="activity" size={15} /></span>
                  {:else}
                    <Dot tone="idle" />
                  {/if}
                </span>
                <span class="flex min-w-0 items-center gap-2">
                  <span class="truncate font-medium leading-5">{name}</span>
                  {#if badge}
                    <Badge
                      variant={thread.status.alert ? "destructive" : "quiet"}
                      size="chrome"
                      class="max-w-[45%]"><span class="truncate">{badge}</span></Badge
                    >
                  {:else}
                    <span class="sr-only">{statusLabel}</span>
                  {/if}
                </span>
                {#if thread.workspace}
                  <span class="col-start-2 hidden truncate text-small text-muted max-[1080px]:block"
                    ><Path path={basename(thread.workspace)} title={thread.workspace} /></span
                  >
                {/if}
              </span>
              <span
                class="flex min-w-0 items-center gap-2 text-small text-muted max-[1080px]:hidden"
              >
                {#if thread.workspace}<span class="shrink-0"><Icon name="folder" size={15} /></span
                  ><Path path={basename(thread.workspace)} title={thread.workspace} />{:else}—{/if}
              </span>
              <span class="text-right text-small text-muted tabular-nums max-sm:hidden"
                >{thread.started ? date(thread.started) : "—"}</span
              >
            </a>
          </li>
        {:else}
          <li class="grid justify-items-center gap-2 py-12 text-muted">
            No matching threads
            <Button
              onclick={() => {
                query = "";
                filter = "all";
                view.workspace = undefined;
              }}>Clear filters</Button
            >
          </li>
        {/each}
      </ul>
      {#if results.length > shown}
        <AutoPage cursor={String(shown)} onpage={() => (shown += 100)} />
      {/if}
    {:else if online && !machine.listError}
      {#if machine.refreshing}
        <Skeleton class="mt-10 h-10" aria-label="Loading threads" />
      {:else}
        <div class="grid justify-items-center gap-2 py-[16dvh] text-center text-muted">
          <Icon name="compose" size={26} />
          <h2 class="text-base font-medium text-ink">No open threads</h2>
          <p>Start a new thread on {machine.label} to see it here.</p>
        </div>
      {/if}
    {/if}
  </div>
</main>
