<script lang="ts">
  import { untrack } from "svelte";
  import type { ChangeTurn, ReadReview, ReviewPage } from "./protocol";
  import DiffFiles from "./DiffFiles.svelte";
  import { errorText } from "./transport";

  let {
    turn,
    readReview,
    scroller,
    workspace,
    focusPath,
    onfocused,
  }: {
    turn: ChangeTurn;
    readReview: ReadReview;
    scroller?: HTMLElement;
    workspace: string;
    focusPath?: string;
    onfocused?: () => void;
  } = $props();
  let container: HTMLElement;
  let near = $state(false);
  $effect(() => {
    if (near) return;
    if (focusPath) {
      near = true;
      return;
    }
    // Expand all must not fetch the entire transcript at once.
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (entry.isIntersecting) near = true;
      },
      { root: scroller ?? null, rootMargin: "240px 0px" },
    );
    observer.observe(container);
    return () => observer.disconnect();
  });
  let page = $state.raw<ReviewPage>();
  let loading = $state(true);
  let error = $state<string>();
  let lifetime: AbortController;
  let retryCursor: string | undefined;
  const identity = $derived(JSON.stringify(turn.changeIds));
  $effect(() => {
    // Refresh only if the immutable set of captures changed.
    if (!near) return;
    void identity;
    const controller = new AbortController();
    lifetime = controller;
    untrack(() => void load());
    return () => controller.abort();
  });

  async function load(cursor?: string, demand?: AbortSignal) {
    const current = lifetime.signal;
    const signal = demand ? AbortSignal.any([current, demand]) : current;
    retryCursor = cursor;
    loading = true;
    error = undefined;
    try {
      const next = await readReview(turn.changeIds, signal, cursor);
      if (signal.aborted) return;
      page = cursor && page ? { ...next, files: [...page.files, ...next.files] } : next;
    } catch (err) {
      if (!signal.aborted) error = errorText(err);
    } finally {
      if (!current.aborted) loading = false;
    }
  }
</script>

<div bind:this={container}>
  <DiffFiles
    files={page?.files ?? []}
    {workspace}
    {readReview}
    {scroller}
    {focusPath}
    {onfocused}
    cursor={page?.cursor}
    {loading}
    {error}
    emptyMessage="No net file changes in this turn."
    onretry={() => void load(retryCursor)}
    onpage={(signal) => void load(page?.cursor, signal)}
  />
</div>
