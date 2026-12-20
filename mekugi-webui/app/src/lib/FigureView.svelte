<script lang="ts">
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
  import { parseFigure, barPercent, type ParsedFigure } from "./figure";

  let {
    raw = "",
    embedded,
    bare = false,
    selectedNode,
  }: { raw?: string; embedded?: ParsedFigure; bare?: boolean; selectedNode?: string } = $props();

  const figure = $derived(embedded ?? parseFigure(raw));
  const maxAbs = $derived(
    figure.kind === "bar" ? Math.max(0, ...figure.items.map((item) => Math.abs(item.value))) : 0,
  );
  const formatNum = (value: number, unit?: string) => (unit ? value + " " + unit : String(value));
</script>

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
    <figcaption class="mb-2 font-semibold">
      {figure.title}{#if figure.unit}<span class="ml-1 text-xs font-normal text-muted"
          >({figure.unit})</span
        >{/if}
    </figcaption>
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
      <div class="overflow-x-auto">
        <table aria-label={figure.title} class="w-full border-collapse text-left text-xs">
          <thead>
            <tr class="border-b border-border text-muted">
              {#each figure.columns as col, c (c)}
                <th scope="col" class="min-w-16 px-2 py-1 font-medium">{col}</th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#each figure.rows as row, r (r)}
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
      {:else if figure.model.family === "status"}<StatusView model={figure.model} />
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
</figure>
