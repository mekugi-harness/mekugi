<script lang="ts">
  import ChevronsDownUp from "@lucide/svelte/icons/chevrons-down-up";
  import ChevronsUpDown from "@lucide/svelte/icons/chevrons-up-down";
  import WrapText from "@lucide/svelte/icons/wrap-text";
  import { preferences } from "./preferences.svelte";
  import { matchReviewedFile } from "./diff";
  import DiffFiles from "./DiffFiles.svelte";
  import TurnFiles from "./TurnFiles.svelte";
  import type { CallerReview, Counts, ReadReview, SavedReview } from "./protocol";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import * as Select from "./ui/select";
  import { caretButton } from "./ui/styles";

  let {
    review,
    readReview,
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
    readReview?: ReadReview;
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

  const files = $derived(review?.files ?? []);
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

  let scroller = $state<HTMLElement>();
  let allChanges = $state(false);
  let toggled = $state<Record<string, boolean>>({});
  let expanded = $state<Record<string, boolean>>({});
  const turns = $derived(review?.turns ?? []);
  const grouped = $derived(!allChanges && !!turns.length && !!readReview);
  const focused = $derived.by(() => {
    if (!grouped || !focusPath) return;
    const paths = new Map<string, string>();
    for (const turn of turns)
      for (const path of turn.filePaths) if (!paths.has(path)) paths.set(path, turn.turnId);
    return matchReviewedFile(
      [...paths].map(([path, id]) => ({ path, id })),
      focusPath,
      review?.workspace,
    )?.id;
  });
  const isOpen = (id: string, index: number) => focused === id || (expanded[id] ?? index === 0);
  const anyOpen = $derived(
    grouped
      ? turns.some((turn, index) => isOpen(turn.turnId, index))
      : files.some((file) => toggled[file.key] ?? !file.generated),
  );
  function setAllOpen(open: boolean) {
    if (grouped) expanded = Object.fromEntries(turns.map((turn) => [turn.turnId, open]));
    else toggled = Object.fromEntries(files.map((file) => [file.key, open]));
  }
  $effect(() => {
    if (focused !== undefined) expanded[focused] = true;
    else if (grouped && focusPath && !loading && !error) onfocused?.();
  });
</script>

{#snippet diffStat(counts: Counts)}
  <span class="inline-flex shrink-0 gap-1 whitespace-nowrap font-mono tabular-nums">
    <span class={counts.Added ? "text-positive" : "text-muted"}>+{counts.Added}</span>
    <span class={counts.Removed ? "text-negative" : "text-muted"}>−{counts.Removed}</span>
  </span>
{/snippet}

<div class="flex h-full min-h-0 flex-col" aria-busy={loading}>
  <div class="px-2.5 pt-2.5 pb-1 text-small">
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
      <Button
        variant="quiet"
        shape="icon"
        size="sm"
        tooltip
        aria-pressed={preferences.diffWrap}
        label={preferences.diffWrap ? "Disable line wrapping" : "Enable line wrapping"}
        onclick={() => preferences.toggleDiffWrap()}
      >
        <WrapText aria-hidden="true" />
      </Button>
      {#if (grouped ? turns.length : files.length) > 1}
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
      {#if turns.length && readReview}
        <Select.Root
          type="single"
          value={allChanges ? "all" : "turn"}
          allowDeselect={false}
          onValueChange={(choice) => (allChanges = choice === "all")}
        >
          <Select.Trigger title="Group changes"
            >{allChanges ? "All changes" : "By turn"}</Select.Trigger
          >
          <Select.Content aria-label="Group changes">
            <Select.Item value="turn" label="By turn">By turn</Select.Item>
            <Select.Item value="all" label="All changes">All changes</Select.Item>
          </Select.Content>
        </Select.Root>
      {/if}
      {#if grouped}
        <span>{turns.length} {turns.length === 1 ? "turn" : "turns"}</span>
      {:else}
        <span
          >Saved Diff{#if headerCount}
            · {headerCount} {headerCount === 1 ? "file" : "files"}{/if}</span
        >
        {#if net}{@render diffStat(net)}{/if}{/if}
      {#if review?.coverage}<span>{review.coverage}</span>{/if}
    </div>
  </div>
  <div bind:this={scroller} class="min-h-0 flex-1 overflow-y-auto overscroll-contain px-2.5 py-2">
    {#if grouped && readReview}
      {#if error}<Alert
          >{error}<Button size="sm" variant="quiet" onclick={onretry}>Retry</Button></Alert
        >{/if}
      <ol class="grid grid-cols-1 gap-2">
        {#each turns as turn, index (JSON.stringify([caller, turn.turnId]))}
          {@const open = isOpen(turn.turnId, index)}
          <li>
            <button
              type="button"
              aria-expanded={open}
              class="flex min-h-11 w-full items-center gap-2 rounded-card px-1 text-left text-small hover:bg-active focus-visible:bg-active {caretButton}"
              onclick={() => (expanded[turn.turnId] = !open)}
            >
              <span class="shrink-0 whitespace-nowrap font-medium"
                >{turn.number
                  ? "Turn " + turn.number
                  : turn.turnId
                    ? "Edit group " + (turns.length - index)
                    : "Unattributed"}</span
              >
              <span class="min-w-0 flex-1 truncate text-body" title={turn.prompt || undefined}
                >{turn.prompt ?? ""}</span
              >
              <span class="shrink-0 whitespace-nowrap text-muted"
                >{turn.filePaths.length} {turn.filePaths.length === 1 ? "file" : "files"}</span
              >
              {#if turn.additions !== null && turn.deletions !== null}
                {@render diffStat({ Added: turn.additions, Removed: turn.deletions })}
              {/if}
            </button>
            {#if open}
              <TurnFiles
                {turn}
                {readReview}
                {scroller}
                workspace={review?.workspace ?? ""}
                focusPath={focused === turn.turnId ? focusPath : undefined}
                {onfocused}
              />
            {/if}
          </li>
        {/each}
      </ol>
    {:else}
      <DiffFiles
        {files}
        workspace={review?.workspace ?? ""}
        {readReview}
        {scroller}
        bind:toggled
        {cursor}
        {loading}
        {error}
        {onpage}
        {onretry}
        {focusPath}
        {onfocused}
      />
    {/if}
  </div>
</div>
