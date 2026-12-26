<script lang="ts">
  import { panFigure } from "./figures/pan";
  import { onDestroy } from "svelte";
  import CardLinks from "./figures/cards/Links.svelte";
  import CardsView from "./figures/cards/View.svelte";
  import DiagramView from "./figures/diagram/View.svelte";
  import MeasurementsView from "./figures/measurements/View.svelte";
  import PrView from "./figures/pr/View.svelte";
  import ReportView from "./figures/report/View.svelte";
  import StatusView from "./figures/status/View.svelte";
  import StepsView from "./figures/steps/View.svelte";
  import TimelineView from "./figures/timeline/View.svelte";
  import Sources from "./figures/shared/View.svelte";
  import FigureDiagram from "./FigureDiagram.svelte";
  import FigureTrend from "./FigureTrend.svelte";
  import Dialog from "./ui/Dialog.svelte";
  import Icon from "./ui/Icon.svelte";
  import { parseFigure, barPercent, type ParsedFigure } from "./figure";
  import {
    extractLegacyCellSortValue,
    extractStatusCellSortValue,
    figureToJson,
    figureToMarkdown,
    isExpandableFigure,
    isInlineStatusFigure,
    nextSortState,
    sortTableRows,
    type TableSort,
  } from "./figure-actions";

  let {
    raw = "",
    embedded,
    bare = false,
    selectedNode,
  }: {
    raw?: string;
    embedded?: ParsedFigure;
    bare?: boolean;
    selectedNode?: string;
  } = $props();

  const figure = $derived(embedded ?? parseFigure(raw));
  const maxAbs = $derived(
    figure.kind === "bar" ? Math.max(0, ...figure.items.map((item) => Math.abs(item.value))) : 0,
  );
  const formatNum = (value: number, unit?: string) => (unit ? value + " " + unit : String(value));

  let tableSort = $state<TableSort>(null);
  let expanded = $state(false);
  let copyState = $state<{ kind: "md" | "json"; status: "copied" | "failed" } | null>(null);
  let copyResetTimer: ReturnType<typeof setTimeout> | undefined;

  $effect(() => {
    void figure;
    tableSort = null;
  });

  onDestroy(() => {
    if (copyResetTimer) clearTimeout(copyResetTimer);
  });

  const sortedLegacyRows = $derived(
    figure.kind === "table"
      ? sortTableRows(figure.rows, tableSort, extractLegacyCellSortValue)
      : [],
  );

  const sortedRichRows = $derived(
    figure.kind === "family" && figure.model.family === "status" && figure.model.type === "table"
      ? sortTableRows(figure.model.rows, tableSort, extractStatusCellSortValue)
      : undefined,
  );

  const markdownText = $derived(
    figureToMarkdown(figure, figure.kind === "table" ? sortedLegacyRows : sortedRichRows),
  );
  const expandable = $derived(isExpandableFigure(figure));
  const inlineStatus = $derived(isInlineStatusFigure(figure));
  const showToolbar = $derived(!bare && !inlineStatus && figure.kind !== "fallback");

  function toggleSort(column: number) {
    tableSort = nextSortState(tableSort, column);
  }

  async function copyFigure(kind: "md" | "json") {
    if (copyResetTimer) clearTimeout(copyResetTimer);
    const payload = kind === "md" ? markdownText : figureToJson(figure, raw);
    if (!payload) return;
    try {
      await navigator.clipboard.writeText(payload);
      copyState = { kind, status: "copied" };
    } catch {
      copyState = { kind, status: "failed" };
    }
    copyResetTimer = setTimeout(
      () => {
        copyState = null;
      },
      copyState.status === "failed" ? 5000 : 1500,
    );
  }

  const actionButtonClass =
    "inline-flex h-6 shrink-0 items-center gap-1 rounded-control px-1.5 text-tiny font-medium text-muted transition-colors hover:bg-active hover:text-ink focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent max-sm:h-8 max-sm:px-2";
</script>

{#snippet actionBar(isLightbox: boolean)}
  {@const mdCopied = copyState?.kind === "md" && copyState.status === "copied"}
  {@const mdFailed = copyState?.kind === "md" && copyState.status === "failed"}
  {@const jsonCopied = copyState?.kind === "json" && copyState.status === "copied"}
  {@const jsonFailed = copyState?.kind === "json" && copyState.status === "failed"}
  <div class="flex shrink-0 items-center gap-1" role="toolbar" aria-label="Figure actions">
    {#if markdownText !== null}
      <button
        type="button"
        class={[actionButtonClass, mdFailed && "text-negative"]}
        aria-label={mdCopied
          ? "Copied Markdown"
          : mdFailed
            ? "Copy Markdown failed"
            : "Copy Markdown"}
        title={mdCopied ? "Copied Markdown" : mdFailed ? "Copy failed" : "Copy as Markdown"}
        onclick={() => copyFigure("md")}
      >
        <Icon name={mdCopied ? "check" : mdFailed ? "close" : "copy"} size={13} />
        <span>{mdCopied ? "Copied" : mdFailed ? "Failed" : "MD"}</span>
      </button>
    {/if}
    <button
      type="button"
      class={[actionButtonClass, jsonFailed && "text-negative"]}
      aria-label={jsonCopied ? "Copied JSON" : jsonFailed ? "Copy JSON failed" : "Copy JSON"}
      title={jsonCopied ? "Copied JSON" : jsonFailed ? "Copy failed" : "Copy as JSON"}
      onclick={() => copyFigure("json")}
    >
      <Icon name={jsonCopied ? "check" : jsonFailed ? "close" : "copy"} size={13} />
      <span>{jsonCopied ? "Copied" : jsonFailed ? "Failed" : "JSON"}</span>
    </button>
    {#if expandable && !isLightbox}
      <button
        type="button"
        class={actionButtonClass}
        aria-label="Expand figure"
        title="Expand figure"
        onclick={() => (expanded = true)}
      >
        <Icon name="expand" size={13} />
      </button>
    {/if}
  </div>
{/snippet}

{#snippet figureContent()}
  {#if figure.kind !== "fallback"}
    {#if figure.kind === "bar"}
      <div class="space-y-1.5" role="group" aria-label={figure.title}>
        {#each figure.items as item, i (i)}
          {@const pct = barPercent(item.value, maxAbs)}
          <div
            class="grid grid-cols-[minmax(0,30%)_minmax(20%,1fr)_fit-content(40%)] items-center gap-2"
          >
            <span class="text-xs text-muted" title={item.label}>{item.label}</span>
            <svg
              class="h-3.5 w-full overflow-visible"
              viewBox="0 0 100 10"
              preserveAspectRatio="none"
              aria-hidden="true"
            >
              <rect
                x="0"
                y="1"
                width={pct}
                height="8"
                rx="2"
                fill="currentColor"
                class="text-accent/80"
              />
            </svg>
            <span class="font-mono text-xs tabular-nums">{formatNum(item.value, figure.unit)}</span>
          </div>
        {/each}
      </div>
    {:else if figure.kind === "table"}
      <div use:panFigure class="overflow-x-auto">
        <table aria-label={figure.title} class="w-full border-collapse text-left text-xs">
          <thead>
            <tr class="border-b border-border text-muted">
              {#each figure.columns as col, c (c)}
                <th
                  scope="col"
                  aria-sort={tableSort?.column === c
                    ? tableSort.direction === "asc"
                      ? "ascending"
                      : "descending"
                    : "none"}
                  class="min-w-16 px-2 py-1 font-medium"
                >
                  <button
                    type="button"
                    class="group/sort inline-flex items-center gap-1 text-left font-medium text-muted transition-colors hover:text-ink focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
                    onclick={() => toggleSort(c)}
                  >
                    <span>{col}</span>
                    <span
                      aria-hidden="true"
                      class={[
                        "text-tiny leading-none transition-opacity",
                        tableSort?.column === c
                          ? "text-accent-ink opacity-100"
                          : "opacity-0 group-hover/sort:opacity-70 group-focus-visible/sort:opacity-70",
                      ]}
                    >
                      {tableSort?.column === c ? (tableSort.direction === "asc" ? "↑" : "↓") : "↕"}
                    </span>
                  </button>
                </th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#each sortedLegacyRows as row, r (r)}
              <tr class="border-b border-border/50 last:border-b-0">
                {#each row as cell, c (c)}
                  <td
                    class="px-2 py-1 tabular-nums"
                    class:whitespace-nowrap={typeof cell === "number"}
                    >{cell === null ? "" : String(cell)}</td
                  >
                {/each}
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else if figure.kind === "trend"}
      <FigureTrend {figure} />
    {:else if figure.kind === "family"}
      {#if figure.model.family === "cards"}<CardsView model={figure.model} />
      {:else if figure.model.family === "diagram"}<DiagramView
          model={figure.model}
          {selectedNode}
        />
      {:else if figure.model.family === "measurements"}<MeasurementsView model={figure.model} />
      {:else if figure.model.family === "pr"}<PrView model={figure.model} />
      {:else if figure.model.family === "report"}<ReportView model={figure.model} />
      {:else if figure.model.family === "status"}<StatusView
          model={figure.model}
          sort={tableSort}
          onsort={toggleSort}
        />
      {:else if figure.model.family === "steps"}<StepsView model={figure.model} />
      {:else if figure.model.family === "timeline"}<TimelineView model={figure.model} />
      {/if}
    {:else}
      <FigureDiagram {figure} {selectedNode} />
    {/if}
    {#if figure.note}
      <p class="mt-2 text-xs text-muted">{figure.note}</p>
    {/if}
    {#if figure.sources}
      {#if figure.kind === "family" && figure.model.family === "cards"}
        <CardLinks links={figure.sources} />
      {:else}
        <Sources sources={figure.sources} />
      {/if}
    {/if}
  {/if}
{/snippet}

<figure
  class={[
    "min-w-0 [overflow-wrap:anywhere] text-sm text-ink",
    bare
      ? ""
      : embedded
        ? "border-t border-border pt-3"
        : "my-2 rounded-lg border border-border bg-surface/60 p-3",
  ]}
>
  {#if figure.kind === "fallback"}
    <figcaption class="font-medium">
      {figure.title ? "Figure: " + figure.title : "Figure unavailable"}
    </figcaption>
    <p class="mt-1 text-xs text-muted">{figure.message}</p>
  {:else}
    {#if showToolbar}
      <figcaption class="mb-2 flex flex-wrap items-center justify-between gap-2">
        <span class="min-w-0 font-semibold">
          {figure.title}{#if figure.unit}<span class="ml-1 text-xs font-normal text-muted"
              >({figure.unit})</span
            >{/if}
        </span>
        {@render actionBar(false)}
      </figcaption>
    {:else}
      <figcaption class="mb-2 font-semibold">
        {figure.title}{#if figure.unit}<span class="ml-1 text-xs font-normal text-muted"
            >({figure.unit})</span
          >{/if}
      </figcaption>
    {/if}
    {#if copyState}
      <p
        role="status"
        class={copyState.status === "failed" ? "mb-2 text-xs text-negative" : "sr-only"}
      >
        {copyState.status === "copied"
          ? copyState.kind === "md"
            ? "Markdown copied."
            : "JSON copied."
          : "Could not copy figure data. Allow clipboard access and retry."}
      </p>
    {/if}
    {@render figureContent()}
  {/if}
</figure>

{#if expanded && figure.kind !== "fallback"}
  <Dialog fullscreen title={figure.title} onclose={() => (expanded = false)}>
    <div class="min-w-0 [overflow-wrap:anywhere] text-sm text-ink">
      <div class="mb-2 flex items-center justify-end gap-2">
        {#if figure.unit}
          <span class="mr-auto text-xs text-muted">({figure.unit})</span>
        {/if}
        {@render actionBar(true)}
      </div>
      {#if copyState}
        <p
          role="status"
          class={copyState.status === "failed" ? "mb-2 text-xs text-negative" : "sr-only"}
        >
          {copyState.status === "copied"
            ? copyState.kind === "md"
              ? "Markdown copied."
              : "JSON copied."
            : "Could not copy figure data. Allow clipboard access and retry."}
        </p>
      {/if}
      {@render figureContent()}
    </div>
  </Dialog>
{/if}
