<script lang="ts">
  import type { UIElement } from "@json-render/core";
  import ChevronLeft from "@lucide/svelte/icons/chevron-left";
  import ChevronRight from "@lucide/svelte/icons/chevron-right";
  import type { LineChart } from "./transcript-visual";

  let { element }: { element: UIElement } = $props();
  const chart = $derived(element.props as unknown as LineChart);
  const last = $derived(chart.labels.length - 1);
  let point = $derived(last);
  const width = 360,
    height = 118;
  const seriesClasses = ["text-accent-ink", "text-positive", "text-warning-ink"];
  const linePatterns = [undefined, "6 4", "2 4"];
  const lineKeys = ["━", "┄", "┈"];
  const domain = $derived.by(() => {
    const values = chart.series.flatMap((series) => series.values);
    const bottom = Math.min(0, ...values),
      top = Math.max(0, ...values);
    return { bottom, top: bottom === top ? top + 1 : top };
  });
  const x = (index: number) => 4 + (index * (width - 8)) / last;
  const y = (value: number) =>
    4 + ((domain.top - value) * (height - 8)) / (domain.top - domain.bottom);
  const ticks = $derived([domain.top, (domain.top + domain.bottom) / 2, domain.bottom]);
  const axisFormat = new Intl.NumberFormat("en", {
    notation: "compact",
    maximumSignificantDigits: 3,
  });
  const exact = (value: number) => String(value) + (chart.unit ? " " + chart.unit : "");
</script>

<figure data-visualization="line" class="grid min-w-0 gap-3 rounded-2xl bg-ground p-4">
  <figcaption class="font-semibold wrap-anywhere">{chart.title}</figcaption>
  {#if chart.unit}<p class="text-sm wrap-anywhere text-muted">{chart.unit}</p>{/if}
  <div class="grid grid-cols-[auto_minmax(0,1fr)] gap-2">
    <div
      class="flex h-32 flex-col justify-between text-small text-muted tabular-nums"
      aria-hidden="true"
    >
      {#each ticks as tick}<span>{axisFormat.format(tick)}</span>{/each}
    </div>
    <div class="min-w-0">
      <svg
        aria-hidden="true"
        class="h-32 w-full overflow-visible"
        viewBox="0 0 {width} {height}"
        preserveAspectRatio="none"
      >
        {#each ticks as tick}
          <line
            x1="0"
            x2={width}
            y1={y(tick)}
            y2={y(tick)}
            class="stroke-rule"
            vector-effect="non-scaling-stroke"
          />
        {/each}
        <line
          x1={x(point)}
          x2={x(point)}
          y1="0"
          y2={height}
          class="stroke-control"
          vector-effect="non-scaling-stroke"
        />
        {#each chart.series as series, index (series.label)}
          <polyline
            class={seriesClasses[index]}
            points={series.values.map((value, i) => `${x(i)},${y(value)}`).join(" ")}
            stroke="currentColor"
            stroke-width="2"
            stroke-dasharray={linePatterns[index]}
            fill="none"
            vector-effect="non-scaling-stroke"
          />
          <line
            class={seriesClasses[index]}
            x1={x(point)}
            x2={x(point)}
            y1={y(series.values[point]) - 0.1}
            y2={y(series.values[point]) + 0.1}
            stroke="currentColor"
            stroke-width="6"
            stroke-linecap="round"
            vector-effect="non-scaling-stroke"
          />
        {/each}
      </svg>
      <div class="flex justify-between gap-2 text-small text-muted">
        <span class="min-w-0 wrap-anywhere">{chart.labels[0]}</span>
        <span class="min-w-0 text-right wrap-anywhere">{chart.labels[last]}</span>
      </div>
      {#if chart.xLabel}<p class="text-center text-small wrap-anywhere text-muted">
          {chart.xLabel}
        </p>{/if}
    </div>
  </div>
  <div class="grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-2">
    <button
      type="button"
      aria-label="Previous point"
      title="Previous point"
      class="flex size-11 items-center justify-center rounded-control hover:bg-active disabled:opacity-40"
      disabled={point === 0}
      onclick={() => (point -= 1)}><ChevronLeft size={16} /></button
    >
    <div aria-live="polite" class="min-w-0 text-sm">
      <p class="font-semibold wrap-anywhere">{chart.labels[point]}</p>
      <ul class="flex flex-wrap gap-x-3 gap-y-1 tabular-nums">
        {#each chart.series as series, index (series.label)}
          <li class="min-w-0 wrap-anywhere">
            <span aria-hidden="true" class={seriesClasses[index]}>{lineKeys[index]}</span>
            {series.label}: {exact(series.values[point])}
          </li>
        {/each}
      </ul>
    </div>
    <button
      type="button"
      aria-label="Next point"
      title="Next point"
      class="flex size-11 items-center justify-center rounded-control hover:bg-active disabled:opacity-40"
      disabled={point === last}
      onclick={() => (point += 1)}><ChevronRight size={16} /></button
    >
  </div>
  <details class="min-w-0">
    <summary class="flex min-h-11 cursor-pointer items-center text-sm font-medium text-accent-ink"
      >View data table</summary
    >
    <div class="min-w-0 overflow-x-auto">
      <table class="w-full text-left text-sm tabular-nums">
        <caption class="sr-only">{chart.title} data</caption>
        <thead>
          <tr class="border-b border-rule">
            <th scope="col" class="p-1">{chart.xLabel ?? "Point"}</th>
            {#each chart.series as series (series.label)}
              <th scope="col" class="p-1">{series.label}</th>
            {/each}
          </tr>
        </thead>
        <tbody>
          {#each chart.labels as pointLabel, index}
            <tr class="border-b border-rule">
              <th scope="row" class="p-1 font-normal">{pointLabel}</th>
              {#each chart.series as series (series.label)}
                <td class="p-1">{exact(series.values[index])}</td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  </details>
</figure>
