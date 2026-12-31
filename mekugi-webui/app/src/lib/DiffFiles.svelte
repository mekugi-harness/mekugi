<script lang="ts">
  import { untrack } from "svelte";
  import type { Attachment } from "svelte/attachments";
  import FileCode from "@lucide/svelte/icons/file-code";
  import Layers from "@lucide/svelte/icons/layers";
  import AutoPage from "./AutoPage.svelte";
  import { matchReviewedFile, preferredScrollBehavior, workspacePath } from "./diff";
  import FileHistory from "./FileHistory.svelte";
  import Path from "./Path.svelte";
  import type { Counts, ReadReview, ReviewedFile } from "./protocol";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import { Skeleton } from "./ui/skeleton";
  import { caretButton, emptyBox } from "./ui/styles";

  let {
    files,
    workspace,
    readReview,
    scroller,
    cursor,
    loading,
    error,
    onpage,
    onretry,
    focusPath,
    onfocused,
    emptyMessage = "No file changes recorded for this thread yet.",
    toggled = $bindable({}),
  }: {
    files: ReviewedFile[];
    workspace: string;
    readReview?: ReadReview;
    scroller?: HTMLElement;
    emptyMessage?: string;
    toggled?: Record<string, boolean>;
    cursor?: string;
    loading: boolean;
    error?: string;
    onpage: (demand: AbortSignal) => void;
    onretry: () => void;
    focusPath?: string;
    onfocused?: () => void;
  } = $props();

  const focusIndex = $derived.by(() => {
    if (!focusPath) return -1;
    const match = matchReviewedFile(files, focusPath, workspace);
    return match ? files.indexOf(match) : -1;
  });

  // Non-generated files start expanded; gitattributes-flagged generated files
  // start collapsed at the bottom like GitHub PRs. An IntersectionObserver
  // preloads diff views as the reader scrolls near them.

  let nearViewport = $state<Record<string, boolean>>({});
  let showHistory = $state<Record<string, boolean>>({});
  const open = (file: ReviewedFile) => toggled[file.key] ?? !file.generated;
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
    } else {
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
          ?.querySelector<HTMLElement>("[data-file-header]");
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

{#if files.length}
  <ul class="grid grid-cols-1 gap-2">
    {#each files as file, index (file.key)}
      {@const eager = !file.generated && index < 2}
      {@const isOpen = open(file)}
      {@const ready = eager || nearViewport[file.key]}
      {@const hasOrigins = Boolean(file.origins.length && readReview)}
      {@const showing = Boolean(showHistory[file.key])}
      <li
        data-file={file.key}
        class:deferred-file={isOpen && !eager}
        class:measuring-file={index <= focusIndex}
        {@attach observeFile(file.key)}
      >
        <div class="overflow-hidden rounded-card bg-raised">
          <div
            data-file-header
            class="flex min-h-11 items-center text-small transition-colors hover:bg-active/80"
          >
            <button
              type="button"
              aria-expanded={isOpen}
              class="flex min-h-11 min-w-0 flex-1 cursor-pointer items-center gap-2 py-1 pl-3 text-left {caretButton}"
              class:pr-3={!hasOrigins}
              class:pr-1.5={hasOrigins}
              onclick={() => {
                const next = !isOpen;
                toggled[file.key] = next;
                if (next && !nearViewport[file.key])
                  nearViewport = { ...nearViewport, [file.key]: true };
              }}
            >
              <FileCode class="size-4 shrink-0 text-muted" strokeWidth={1.65} aria-hidden="true" />
              {#if file.status}<span class="flex-none font-mono text-code text-muted"
                  >{file.status}</span
                >{/if}
              <span class="min-w-0 flex-1 truncate text-body"
                ><Path path={workspacePath(file.path, workspace)} /></span
              >
              {#if file.generated}
                <span class="shrink-0 rounded-full bg-active px-2 py-0.5 text-label text-muted"
                  >Generated</span
                >
              {/if}
              {@render diffStat(file.counts)}
            </button>
            {#if hasOrigins}
              <Button
                variant="quiet"
                shape="icon"
                size="sm"
                tooltip
                aria-expanded={showing}
                aria-pressed={showing}
                class="mr-1.5"
                label={showing
                  ? `Hide changes (${file.origins.length})`
                  : `Show changes (${file.origins.length})`}
                onclick={() => {
                  const next = !showing;
                  showHistory[file.key] = next;
                  if (next) {
                    toggled[file.key] = true;
                    if (!nearViewport[file.key])
                      nearViewport = { ...nearViewport, [file.key]: true };
                  }
                }}
              >
                <Layers aria-hidden="true" />
              </Button>
            {/if}
          </div>
          {#if isOpen}
            <div class="px-2.5 pb-2.5">
              {#if ready}
                <FileHistory {file} {workspace} {readReview} show={showing} />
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
        </div>
      </li>
    {/each}
  </ul>
{:else if loading}
  <Skeleton class="h-9 bg-active" />
{:else if !error}
  <p class={emptyBox}>{emptyMessage}</p>
{/if}
{#if error}
  <Alert>{error}<Button size="sm" variant="quiet" onclick={onretry}>Retry</Button></Alert>
{/if}
{#if cursor}<AutoPage {cursor} ready={!loading && !error} {onpage} />{/if}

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
