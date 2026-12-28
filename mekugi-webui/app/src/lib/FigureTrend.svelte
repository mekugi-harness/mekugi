<script lang="ts">
  import { panFigure } from "./figures/pan";
  import { trendScale, type TrendFigure } from "./figure";

  let { figure, preview }: { figure: TrendFigure; preview: boolean } = $props();

  const PALETTE = [
    "var(--accent)",
    "var(--kind-run)",
    "var(--live)",
    "var(--working)",
    "var(--negative)",
    "var(--kind-read)",
    "var(--marker-image)",
    "var(--mk-sky)",
  ];

  let containerWidth = $state(600);
  const W = $derived(Math.max(240, containerWidth));
  const H = 200;
  let hiddenIndices = $state<Set<number>>(new Set());
  let activeIndex = $state(0);

  $effect(() => {
    if (activeIndex >= figure.labels.length) {
      activeIndex = Math.max(0, figure.labels.length - 1);
    }
  });

  const visibleSeries = $derived(figure.series.filter((_, si) => !hiddenIndices.has(si)));

  const scale = $derived(
    trendScale((visibleSeries.length ? visibleSeries : figure.series).flatMap((s) => s.values)),
  );
  const PAD = $derived({
    top: 14,
    right: 16,
    bottom: 26,
    left: Math.max(42, ...scale.ticks.map((t) => t.label.length * 7 + 12)),
  });
  const plotW = $derived(W - PAD.left - PAD.right);
  const plotH = $derived(H - PAD.top - PAD.bottom);

  const xAt = (i: number) =>
    figure.labels.length <= 1
      ? PAD.left + plotW / 2
      : PAD.left + (i / (figure.labels.length - 1)) * plotW;

  const yAt = (v: number) => PAD.top + (1 - scale.position(v)) * plotH;

  const formatVal = (v: number) => (figure.unit ? String(v) + " " + figure.unit : String(v));

  function toggleSeries(index: number) {
    const next = new Set(hiddenIndices);
    if (next.has(index)) {
      next.delete(index);
    } else {
      const visibleCount = figure.series.reduce((acc, _, i) => acc + (next.has(i) ? 0 : 1), 0);
      if (visibleCount > 1) {
        next.add(index);
      }
    }
    hiddenIndices = next;
  }

  function handlePointer(event: PointerEvent) {
    const target = event.currentTarget as SVGSVGElement;
    if (figure.labels.length <= 1) return;
    let relX: number;
    const ctm = typeof target.getScreenCTM === "function" ? target.getScreenCTM() : null;
    if (ctm && typeof DOMPoint !== "undefined") {
      relX = new DOMPoint(event.clientX, event.clientY).matrixTransform(ctm.inverse()).x;
    } else {
      const rect = target.getBoundingClientRect();
      if (rect.width <= 0) return;
      relX = ((event.clientX - rect.left) / rect.width) * W;
    }
    const frac = Math.min(1, Math.max(0, (relX - PAD.left) / plotW));
    activeIndex = Math.round(frac * (figure.labels.length - 1));
  }

  function handleKeydown(event: KeyboardEvent) {
    if (event.key === "ArrowLeft" || event.key === "ArrowDown") {
      event.preventDefault();
      activeIndex = Math.max(0, activeIndex - 1);
    } else if (event.key === "ArrowRight" || event.key === "ArrowUp") {
      event.preventDefault();
      activeIndex = Math.min(figure.labels.length - 1, activeIndex + 1);
    } else if (event.key === "Home") {
      event.preventDefault();
      activeIndex = 0;
    } else if (event.key === "End") {
      event.preventDefault();
      activeIndex = Math.max(0, figure.labels.length - 1);
    }
  }

  const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });
  function axisLabel(label: string) {
    const parts = Array.from(segmenter.segment(label), (part) => part.segment);
    return parts.length <= 9 ? label : parts.slice(0, 4).join("") + "…" + parts.slice(-3).join("");
  }
  const stride = $derived(
    Math.max(1, Math.ceil((figure.labels.length - 1) / Math.max(1, Math.floor(plotW / 100)))),
  );
</script>

<div class="space-y-2" bind:clientWidth={containerWidth}>
  {#if !preview}
    <div class="flex flex-wrap items-center gap-1.5" role="group" aria-label="Series legend">
      {#each figure.series as s, si (si)}
        {@const hidden = hiddenIndices.has(si)}
        {@const color = PALETTE[si % PALETTE.length]}
        <button
          type="button"
          onclick={() => toggleSeries(si)}
          aria-pressed={!hidden}
          class="inline-flex min-h-11 min-w-11 max-w-full items-center gap-1.5 rounded-full px-2 py-0.5 text-xs transition-opacity {hidden
            ? 'text-muted line-through'
            : 'bg-raised/60 text-ink'}"
        >
          <span
            class="inline-block h-2 w-2 rounded-full"
            style:background-color={color}
            aria-hidden="true"
          ></span>
          <span>{s.name}</span>
        </button>
      {/each}
    </div>
  {/if}

  <div class="contents" inert={preview}>
    <svg
      class="h-[200px] w-full touch-pan-y select-none rounded bg-ground/40"
      viewBox="0 0 {W} {H}"
      role="slider"
      aria-valuemin="1"
      aria-valuemax={figure.labels.length}
      aria-valuenow={activeIndex + 1}
      aria-valuetext={[
        figure.labels[activeIndex],
        ...visibleSeries.map((s) => s.name + " " + formatVal(s.values[activeIndex])),
      ].join(", ")}
      tabindex="0"
      aria-label={figure.title + " trend chart. Use left and right arrow keys to inspect points."}
      onpointermove={handlePointer}
      onpointerdown={handlePointer}
      onkeydown={handleKeydown}
    >
      {#each scale.ticks as t, ti (ti)}
        {@const ty = yAt(t.value)}
        <line
          x1={PAD.left}
          y1={ty}
          x2={W - PAD.right}
          y2={ty}
          stroke="var(--border)"
          stroke-dasharray="3 3"
        />
        <text x={PAD.left - 6} y={ty + 3} text-anchor="end" fill="var(--muted)" font-size="10">
          {t.label}
        </text>
      {/each}

      <line
        x1={xAt(activeIndex)}
        y1={PAD.top}
        x2={xAt(activeIndex)}
        y2={H - PAD.bottom}
        stroke="var(--control)"
        stroke-width="1"
      />

      {#each figure.series as s, si (si)}
        {#if !hiddenIndices.has(si)}
          {@const color = PALETTE[si % PALETTE.length]}
          {@const points = s.values.map((v, i) => xAt(i) + "," + yAt(v)).join(" ")}
          <polyline
            fill="none"
            stroke={color}
            stroke-width="2"
            stroke-linejoin="round"
            stroke-linecap="round"
            {points}
          />
          <circle
            cx={xAt(activeIndex)}
            cy={yAt(s.values[activeIndex])}
            r="4"
            fill={color}
            stroke="var(--surface)"
            stroke-width="1.5"
          />
        {/if}
      {/each}

      {#each figure.labels as lbl, i (i)}
        {#if i === figure.labels.length - 1 || (i % stride === 0 && figure.labels.length - 1 - i >= stride)}
          <text
            x={xAt(i)}
            y={H - 8}
            text-anchor={figure.labels.length === 1
              ? "middle"
              : i === 0
                ? "start"
                : i === figure.labels.length - 1
                  ? "end"
                  : "middle"}
            fill={i === activeIndex ? "var(--text)" : "var(--muted)"}
            font-weight={i === activeIndex ? "600" : "400"}
            font-size="10"
          >
            {axisLabel(lbl)}
          </text>
        {/if}
      {/each}
    </svg>
  </div>

  <div
    class="flex flex-wrap items-center gap-x-3 gap-y-1 rounded bg-raised/40 px-2.5 py-1.5 text-xs"
    data-trend-readout
  >
    <span class="font-medium text-ink">{figure.labels[activeIndex]}</span>
    {#each figure.series as s, si (si)}
      {#if !hiddenIndices.has(si)}
        <span class="inline-flex items-center gap-1 tabular-nums">
          <span
            class="inline-block h-2 w-2 rounded-full"
            style:background-color={PALETTE[si % PALETTE.length]}
            aria-hidden="true"
          ></span>
          <span class="text-muted">{s.name}:</span>
          <span class="font-mono text-ink">{formatVal(s.values[activeIndex])}</span>
        </span>
      {/if}
    {/each}
  </div>

  {#snippet values()}
    <div use:panFigure class="mt-1.5 overflow-x-auto">
      <table aria-label={figure.title} class="w-full border-collapse text-left">
        <thead>
          <tr class="border-b border-border text-muted">
            <th scope="col" class="px-2 py-1 font-medium">Point</th>
            {#each figure.series as s, si (si)}
              <th scope="col" class="px-2 py-1 font-medium">
                {s.name}{#if figure.unit}
                  ({figure.unit}){/if}
              </th>
            {/each}
          </tr>
        </thead>
        <tbody>
          {#each figure.labels as lbl, i (i)}
            <tr
              class="border-b border-border/50 last:border-b-0 {i === activeIndex
                ? 'bg-accent-tint/50'
                : ''}"
            >
              <th scope="row" class="px-2 py-1">{lbl}</th>
              {#each figure.series as s, si (si)}
                <td class="px-2 py-1 font-mono tabular-nums whitespace-nowrap">{s.values[i]}</td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/snippet}
  {#if preview}
    <div class="text-xs">{@render values()}</div>
  {:else}
    <details class="text-xs">
      <summary class="min-h-11 cursor-pointer leading-[44px] text-muted hover:text-ink"
        >Show underlying data</summary
      >
      {@render values()}
    </details>
  {/if}
</div>
