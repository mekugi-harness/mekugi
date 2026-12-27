<script lang="ts">
  import { untrack } from "svelte";
  import ChevronsDownUp from "@lucide/svelte/icons/chevrons-down-up";
  import ChevronsUpDown from "@lucide/svelte/icons/chevrons-up-down";
  import FileCode from "@lucide/svelte/icons/file-code";
  import { preferences } from "./preferences.svelte";
  import type { Attachment } from "svelte/attachments";
  import AgentName from "./AgentName.svelte";
  import AutoPage from "./AutoPage.svelte";
  import { matchReviewedFile, preferredScrollBehavior, workspacePath } from "./diff";
  import DiffView from "./DiffView.svelte";
  import Path from "./Path.svelte";
  import type { CallerReview, Counts, ReviewedFile, SavedReview } from "./protocol";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import * as Select from "./ui/select";
  import { Skeleton } from "./ui/skeleton";
  import { caret, emptyBox } from "./ui/styles";

  let {
    review,
    caller,
    callers,
    overview,
    callerLabel,
    oncaller,
    cursor,
    loading,
    error,
    onpage,
    onretry,
    focusPath,
    onfocused,
  }: {
    review: SavedReview | null;
    caller: string;
    callers: CallerReview[];
    overview?: { fileCount: number; counts: SavedReview["counts"] };
    callerLabel: (caller: string) => string;
    oncaller: (caller: string) => void;
    cursor?: string;
    loading: boolean;
    error?: string;
    onpage: (demand: AbortSignal) => void;
    onretry: () => void;
    focusPath?: string;
    onfocused?: () => void;
  } = $props();

  const wrap = false;
  const files = $derived(review?.files ?? []);
  const focusIndex = $derived.by(() => {
    if (!focusPath) return -1;
    const match = matchReviewedFile(files, focusPath, review?.workspace ?? "");
    return match ? files.indexOf(match) : -1;
  });
  const selectedCaller = $derived(
    caller ? callers.find((choice) => choice.caller === caller) : undefined,
  );
  const headerCount = $derived(selectedCaller ? selectedCaller.count : review?.fileCount);
  const net = $derived(selectedCaller ? selectedCaller.counts : review?.counts.Net);
  const callerChoices = $derived([
    {
      value: "all",
      label: "All callers",
      count: overview?.fileCount ?? review?.fileCount ?? 0,
      counts: overview?.counts.Net ?? review?.counts.Net,
    },
    ...callers.map((choice) => ({
      value: choice.caller,
      label: callerLabel(choice.caller),
      count: choice.count,
      counts: choice.counts,
    })),
  ]);
  // Every file starts expanded by default; an IntersectionObserver preloads
  // diff views as the reader scrolls near them so large reviews stay snappy.
  let toggled = $state<Record<string, boolean>>({});
  let nearViewport = $state<Record<string, boolean>>({});
  let scroller = $state<HTMLElement>();
  const open = (file: ReviewedFile) => toggled[file.key] ?? true;
  const anyOpen = $derived(files.some((file) => open(file)));

  function setAllOpen(nextOpen: boolean) {
    const nextState: Record<string, boolean> = {};
    for (const file of files) nextState[file.key] = nextOpen;
    toggled = nextState;
  }

  let observer: IntersectionObserver | undefined;
  const observedNodes = new Map<HTMLElement, string>();
  $effect(() => {
    const root = scroller ?? null;
    const io = new IntersectionObserver(
      (entries) => {
        let changed = false;
        const nextNear = { ...nearViewport };
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          const target = entry.target as HTMLElement;
          io.unobserve(target);
          observedNodes.delete(target);
          const key = target.dataset.file;
          if (key && !nextNear[key]) {
            nextNear[key] = true;
            changed = true;
          }
        }
        if (changed) nearViewport = nextNear;
      },
      { root, rootMargin: "240px 0px" },
    );
    observer = io;
    for (const node of observedNodes.keys()) io.observe(node);
    return () => {
      io.disconnect();
      if (observer === io) observer = undefined;
    };
  });

  const observeFile =
    (key: string): Attachment<HTMLElement> =>
    (node) => {
      observedNodes.set(node, key);
      observer?.observe(node);
      return () => {
        observedNodes.delete(node);
        observer?.unobserve(node);
      };
    };

  let focusPageRequest: AbortController | undefined;
  let focusPageCursor = "";
  $effect(() => () => focusPageRequest?.abort());
  $effect(() => {
    const target = focusPath;
    const found = focusIndex >= 0;
    const nextCursor = cursor ?? "";
    untrack(() => {
      if (!target || found || (focusPageCursor && focusPageCursor !== nextCursor)) {
        focusPageRequest?.abort();
        focusPageRequest = undefined;
        focusPageCursor = "";
      }
    });
  });
  $effect(() => {
    if (!focusPath || focusIndex >= 0 || loading || error) return;
    if (cursor) {
      if (focusPageCursor === cursor) return;
      focusPageCursor = cursor;
      focusPageRequest = new AbortController();
      untrack(() => onpage(focusPageRequest!.signal));
    } else if (review) {
      onfocused?.();
    }
  });

  $effect(() => {
    const viewport = scroller;
    if (focusIndex < 0 || !viewport) return;
    const preceding = files.slice(0, focusIndex + 1);
    const match = preceding[focusIndex];
    untrack(() => {
      toggled[match.key] = true;
      const ready = { ...nearViewport };
      for (const file of preceding) ready[file.key] = true;
      nearViewport = ready;
    });
    // Measure the rows up to the target before scrolling. Their remembered
    // sizes keep the target in place when offscreen deferral resumes.
    let scrollFrame = 0;
    let doneFrame = 0;
    const measureFrame = requestAnimationFrame(() => {
      scrollFrame = requestAnimationFrame(() => {
        const summary = [...viewport.querySelectorAll<HTMLElement>("[data-file]")]
          .find((node) => node.dataset.file === match.key)
          ?.querySelector("summary");
        if (summary) {
          const behavior = preferredScrollBehavior();
          if (viewport.scrollHeight > viewport.clientHeight) {
            const top = summary.getBoundingClientRect().top - viewport.getBoundingClientRect().top;
            viewport.scrollBy({ top, behavior });
          } else {
            summary.scrollIntoView({ block: "start", behavior });
          }
        }
        doneFrame = requestAnimationFrame(() => onfocused?.());
      });
    });
    return () => {
      cancelAnimationFrame(measureFrame);
      cancelAnimationFrame(scrollFrame);
      cancelAnimationFrame(doneFrame);
    };
  });
</script>

{#snippet diffStat(counts: Counts)}
  <span class="inline-flex shrink-0 gap-1 whitespace-nowrap font-mono tabular-nums">
    <span class={counts.Added ? "text-positive" : "text-muted"}>+{counts.Added}</span>
    <span class={counts.Removed ? "text-negative" : "text-muted"}>−{counts.Removed}</span>
  </span>
{/snippet}

<div class="flex h-full min-h-0 flex-col" aria-busy={loading}>
  <div class="px-4 pt-3 pb-1 text-small">
    <div class="flex items-center gap-2">
      <h2 class="mr-auto text-base font-[560]">Changes</h2>
      {#if preferences.liveDiff}
        <span class="inline-flex shrink-0 items-center gap-1.5 text-muted"
          ><span class="size-1.5 rounded-full bg-live"></span>Live Diff</span
        >
      {/if}
      {#if callers.length}
        <Select.Root
          type="single"
          items={callerChoices}
          value={caller || "all"}
          allowDeselect={false}
          loop
          onValueChange={(choice) => oncaller(choice === "all" ? "" : choice)}
        >
          <Select.Trigger title="Caller">
            <span class="sr-only">Caller:</span>
            <span class="truncate text-ink">{caller ? callerLabel(caller) : "All callers"}</span>
          </Select.Trigger>
          <Select.Content sideOffset={6} collisionPadding={8} aria-label="Caller">
            {#each callerChoices as choice (choice.value)}
              <Select.Item value={choice.value} label={choice.label}>
                <span class="block truncate">{choice.label}</span>
                <span class="flex items-center gap-1.5 text-small text-muted">
                  {#if choice.count}
                    {#if choice.counts}{@render diffStat(choice.counts)} ·
                    {/if}
                    {choice.count}
                    {choice.count === 1 ? "file" : "files"}
                  {:else}
                    No saved changes
                  {/if}
                </span>
              </Select.Item>
            {/each}
          </Select.Content>
        </Select.Root>
      {/if}
      {#if files.length > 1}
        <Button
          variant="quiet"
          shape="icon"
          size="sm"
          tooltip
          label={anyOpen ? "Collapse all" : "Expand all"}
          onclick={() => setAllOpen(!anyOpen)}
        >
          {#if anyOpen}<ChevronsDownUp aria-hidden="true" />{:else}<ChevronsUpDown
              aria-hidden="true"
            />{/if}
        </Button>
      {/if}
    </div>
    <div class="flex flex-wrap items-center gap-x-2 gap-y-1 text-muted tabular-nums">
      <span
        >Saved Diff{#if headerCount}
          · {headerCount} {headerCount === 1 ? "file" : "files"}{/if}</span
      >
      {#if net}{@render diffStat(net)}{/if}
      {#if review?.coverage}<span>{review.coverage}</span>{/if}
    </div>
  </div>
  <div bind:this={scroller} class="min-h-0 flex-1 overflow-y-auto overscroll-contain px-4 py-3">
    {#if files.length}
      <ul class="grid grid-cols-1 gap-2">
        {#each files as file, index (file.key)}
          {@const eager = index < 2}
          {@const isOpen = open(file)}
          {@const ready = eager || nearViewport[file.key]}
          <li
            data-file={file.key}
            class:deferred-file={isOpen && !eager}
            class:measuring-file={index <= focusIndex}
            {@attach observeFile(file.key)}
          >
            <details
              class="group/disclosure overflow-hidden rounded-card border border-rule"
              open={isOpen}
              ontoggle={(e) => {
                const now = (e.currentTarget as HTMLDetailsElement).open;
                if (now !== open(file)) toggled[file.key] = now;
                if (now && !nearViewport[file.key])
                  nearViewport = { ...nearViewport, [file.key]: true };
              }}
            >
              <summary
                class="flex min-h-11 cursor-pointer items-center gap-2 px-3 py-1 text-small transition-colors hover:bg-active/80 {caret}"
              >
                <FileCode
                  class="size-4 shrink-0 text-muted"
                  strokeWidth={1.65}
                  aria-hidden="true"
                />
                {#if file.status}<span class="flex-none font-mono text-code text-muted"
                    >{file.status}</span
                  >{/if}
                <span class="min-w-0 flex-1 truncate text-body"
                  ><Path path={workspacePath(file.path, review?.workspace ?? "")} /></span
                >
                {@render diffStat(file.counts)}
              </summary>
              {#if isOpen}
                <div class="px-2.5 pb-2.5">
                  {#if file.origins.length}
                    <ul class="flex flex-wrap gap-x-3 gap-y-1 pt-1.5 text-small text-muted">
                      {#each file.origins as origin (origin.Change)}
                        <li class="flex items-center gap-1.5">
                          {#if origin.Caller}<AgentName
                              name={origin.Caller}
                              current=""
                              quiet
                            />{/if}
                          <span>{origin.Source}</span>
                          <span class="font-mono">{origin.Change}</span>
                        </li>
                      {/each}
                    </ul>
                  {/if}
                  {#if ready}
                    <DiffView file={file.diff} workspace={review?.workspace ?? ""} {wrap} />
                  {:else}
                    <div
                      class="mt-1.5 grid gap-1.5 rounded-card bg-raised p-3"
                      aria-label="Loading diff"
                    >
                      <Skeleton class="h-3.5 w-3/4 bg-active" />
                      <Skeleton class="h-3.5 w-1/2 bg-active" />
                      <Skeleton class="h-3.5 w-5/6 bg-active" />
                    </div>
                  {/if}
                </div>
              {/if}
            </details>
          </li>
        {/each}
      </ul>
    {:else if loading && !review}
      <Skeleton class="h-9 bg-active" />
    {:else if !error}
      <p class={emptyBox}>No file changes recorded for this thread yet.</p>
    {/if}
    {#if error}
      <Alert>{error}<Button size="sm" variant="quiet" onclick={onretry}>Retry</Button></Alert>
    {/if}
    {#if cursor}<AutoPage {cursor} ready={!loading && !error} {onpage} />{/if}
  </div>
</div>

<style>
  .deferred-file {
    content-visibility: auto;
    /* Reserve the summary height before the browser has measured the file. */
    contain-intrinsic-block-size: auto 2.25rem;
  }

  .deferred-file:focus-within,
  .deferred-file.measuring-file {
    content-visibility: visible;
  }
</style>
