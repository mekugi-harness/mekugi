<script lang="ts">
  import type { TrendFigure } from "./figure";

  let { figure }: { figure: TrendFigure } = $props();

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

  const W = 600;
  const H = 200;
  const PAD = { top: 14, right: 16, bottom: 26, left: 42 };
  const plotW = W - PAD.left - PAD.right;
  const plotH = H - PAD.top - PAD.bottom;

  let hiddenIndices = $state<Set<number>>(new Set());
  let activeIndex = $state(0);

  $effect(() => {
    if (activeIndex >= figure.labels.length) {
      activeIndex = Math.max(0, figure.labels.length - 1);
    }
  });

  const visibleSeries = $derived(figure.series.filter((_, si) => !hiddenIndices.has(si)));

  const bounds = $derived.by(() => {
    const pool = (visibleSeries.length > 0 ? visibleSeries : figure.series).flatMap(
      (s) => s.values,
    );
    let min = Math.min(...pool, 0);
    let max = Math.max(...pool, 1);
    if (min === max) max = min + 1;
    const pad = (max - min) * 0.08;
    min = min < 0 ? min - pad : Math.max(0, min - pad);
    max = max + pad;
    return { min, max };
  });

  const xAt = (i: number) =>
    figure.labels.length <= 1
      ? PAD.left + plotW / 2
      : PAD.left + (i / (figure.labels.length - 1)) * plotW;

  const yAt = (v: number) =>
    PAD.top + plotH - ((v - bounds.min) / (bounds.max - bounds.min)) * plotH;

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
    if (event.key === "ArrowLeft") {
      event.preventDefault();
      activeIndex = Math.max(0, activeIndex - 1);
    } else if (event.key === "ArrowRight") {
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

  const ticks = $derived([bounds.max, (bounds.max + bounds.min) / 2, bounds.min]);
</script>

<div class="space-y-2">
  <div class="flex flex-wrap items-center gap-1.5" role="group" aria-label="Series legend">
    {#each figure.series as s, si (si)}
      {@const hidden = hiddenIndices.has(si)}
      {@const color = PALETTE[si % PALETTE.length]}
      <button
        type="button"
        onclick={() => toggleSeries(si)}
        aria-pressed={!hidden}
        class="inline-flex items-center gap-1.5 rounded-full border border-border px-2 py-0.5 text-xs transition-opacity {hidden
          ? 'opacity-45 line-through'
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

  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <svg
    class="h-48 w-full touch-pan-y select-none rounded border border-border/60 bg-ground/40"
    viewBox="0 0 {W} {H}"
    role="img"
    tabindex="0"
    aria-label={figure.title + " trend chart. Use left and right arrow keys to inspect points."}
    onpointermove={handlePointer}
    onpointerdown={handlePointer}
    onkeydown={handleKeydown}
  >
    {#each ticks as t, ti (ti)}
      {@const ty = yAt(t)}
      <line
        x1={PAD.left}
        y1={ty}
        x2={W - PAD.right}
        y2={ty}
        stroke="var(--border)"
        stroke-dasharray="3 3"
      />
      <text x={PAD.left - 6} y={ty + 3} text-anchor="end" fill="var(--muted)" font-size="10">
        {Number.isInteger(t) ? t : t.toFixed(1)}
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
      {#if i === 0 || i === figure.labels.length - 1 || i === activeIndex}
        <text
          x={xAt(i)}
          y={H - 8}
          text-anchor={i === 0 ? "start" : i === figure.labels.length - 1 ? "end" : "middle"}
          fill={i === activeIndex ? "var(--text)" : "var(--muted)"}
          font-weight={i === activeIndex ? "600" : "400"}
          font-size="10"
        >
          {lbl}
        </text>
      {/if}
    {/each}
  </svg>

  <div
    class="flex flex-wrap items-center gap-x-3 gap-y-1 rounded border border-border/60 bg-raised/40 px-2.5 py-1.5 text-xs"
    aria-live="polite"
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

  <details class="text-xs">
    <summary class="cursor-pointer text-muted hover:text-ink">Show underlying data</summary>
    <div class="mt-1.5 overflow-x-auto">
      <table class="w-full border-collapse text-left">
        <thead>
          <tr class="border-b border-border text-muted">
            <th class="px-2 py-1 font-medium">Point</th>
            {#each figure.series as s, si (si)}
              <th class="px-2 py-1 font-medium">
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
              <td class="px-2 py-1">{lbl}</td>
              {#each figure.series as s, si (si)}
                <td class="px-2 py-1 font-mono tabular-nums">{s.values[i]}</td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  </details>
</div>
