<script lang="ts">
  import { interval, stamp, type Model, type Span } from "./model";
  let { model, preview }: { model: Model; preview: boolean } = $props();
  let inspected = $state.raw<Span>();
  let expanded = $state(false);
  function percent(n: number, lo: number, hi: number) {
    return (
      100 * (Number.isFinite(hi - lo) ? (n - lo) / (hi - lo) : (n / 2 - lo / 2) / (hi / 2 - lo / 2))
    );
  }
</script>

{#if "invalid" in model}
  <p class="text-muted">Invalid timeline data</p>
{:else}
  {@const { axis, lanes, markers } = model}
  {@const { min, max } = axis}
  {@const items = lanes.flatMap((l) =>
    l.spans.map((s) => ({ span: s, text: interval(axis, l.label, s) })),
  )}
  {@const dense = lanes.length > 6 || items.length > 16 || markers.length > 5}
  {@const current =
    items.find((item) => item.span === inspected) ??
    items.find((item) => item.span.state === "blocked") ??
    items[0]}
  <div class="timeline text-xs tabular-nums">
    {#if dense && !preview}
      <button
        type="button"
        class="min-h-11 text-accent underline sm:min-h-8"
        aria-expanded={expanded}
        onclick={() => (expanded = !expanded)}
        >{expanded ? "Collapse" : "Inspect"}
        {lanes.length} lanes · {items.length} intervals · {markers.length} milestones</button
      >
    {/if}
    <div class="chart" class:compact={dense && !expanded} inert={preview || (dense && !expanded)}>
      {#each lanes as lane, i (i)}
        <div class="name">{lane.label}</div>
        <div class="track">
          {#each lane.spans as s, j (j)}
            {@const x = percent(s.start, min, max)}
            <button
              type="button"
              class="span"
              aria-label={interval(axis, lane.label, s)}
              data-tone={s.state}
              aria-pressed={s === current?.span}
              style:left={x + "%"}
              style:width={percent(s.end, min, max) - x + "%"}
              onpointerenter={() => (inspected = s)}
              onfocus={() => (inspected = s)}
              onclick={() => (inspected = s)}
            >
              <span>{s.label ?? s.state ?? ""}</span>
            </button>
          {/each}
        </div>
      {/each}
      <div class="guides" aria-hidden="true">
        {#each markers as marker, i (i)}
          <div class="line" data-tone={marker.tone} style:left={percent(marker.at, min, max) + "%"}>
            <b>{i + 1}</b>
          </div>
        {/each}
      </div>
    </div>
    <div class="axis text-muted">
      <span>{axis.label} →</span>
      <div><span>{stamp(axis, min)}</span><span>{stamp(axis, max)}</span></div>
    </div>
    {#if preview}
      <ul class="mt-2">
        {#each items as item, i (i)}
          <li>{item.text}</li>
        {/each}
        {#each markers as marker, i (i)}
          <li>{i + 1} {marker.label} · {stamp(axis, marker.at)}</li>
        {/each}
      </ul>
    {:else}
      {#if !dense || expanded}
        <div class="flex flex-wrap gap-x-4 gap-y-1 my-2">
          {#each markers as marker, i (i)}
            <span data-tone={marker.tone}
              ><b>{i + 1}</b> {marker.label} · {stamp(axis, marker.at)}</span
            >
          {/each}
        </div>
        {#if current}
          <p aria-live="polite">{current.text}</p>
        {/if}
      {/if}
      <details>
        <summary class="cursor-pointer py-3 text-accent sm:py-2"
          >Exact intervals ({items.length})</summary
        >
        <ul class="divide-y divide-border">
          {#each items as item, i (i)}
            <li>
              <button
                type="button"
                class="min-h-11 w-full py-2 text-left aria-pressed:text-accent"
                aria-pressed={item.span === current?.span}
                onclick={() => {
                  inspected = item.span;
                  if (dense) expanded = true;
                }}>{item.text}</button
              >
            </li>
          {/each}
          {#each markers as marker, i (i)}
            <li class="py-2">{marker.label} · {stamp(axis, marker.at)}</li>
          {/each}
        </ul>
      </details>
    {/if}
  </div>
{/if}

<style>
  .timeline {
    --gutter: min(26%,8rem);
    overflow-wrap: anywhere;
  }
  .chart,
  .axis {
    display: grid;
    grid-template-columns: var(--gutter) minmax(0, 1fr);
    position: relative;
    margin-right: 0.625rem;
  }
  .chart {
    padding-top: 1.25rem;
  }
  .name {
    align-self: center;
    padding-right: 0.5rem;
    font-weight: 500;
  }
  .track {
    position: relative;
    min-height: 2.75rem;
    background: linear-gradient(to right, var(--border) 1px, transparent 1px) 0 0/25% 100%;
    border-right: 1px solid var(--border);
  }
  .span {
    position: absolute;
    inset-block: 0;
    cursor: pointer;
    min-width: 2px;
    container-type: inline-size;
    color: var(--muted);
    display: grid;
    align-items: center;
    grid-template-columns: minmax(0, 1fr);
  }
  .span span {
    background: color-mix(in srgb, currentColor 17%, transparent);
    border: 1px solid currentColor;
    border-radius: 0.375rem;
    height: 1.625rem;
    line-height: 1.5rem;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    font-weight: 500;
  }
  .span[data-tone="blocked"] span {
    background: transparent;
    border: 2px dashed;
  }
  .span[aria-pressed="true"] span {
    background: color-mix(in srgb, currentColor 26%, transparent);
    font-weight: 600;
  }
  [data-tone="running"],
  [data-tone="passed"],
  [data-tone="success"] {
    color: var(--positive);
  }
  [data-tone="pending"],
  [data-tone="warning"] {
    color: var(--pill-warning-ink);
  }
  [data-tone="failed"],
  [data-tone="danger"] {
    color: var(--negative);
  }
  [data-tone="info"] {
    color: var(--accent);
  }
  .guides {
    position: absolute;
    inset: 0 0 0 var(--gutter);
    pointer-events: none;
  }
  .line {
    position: absolute;
    inset-block: 0;
    border-left: 1px dashed;
  }
  b {
    display: inline-grid;
    place-items: center;
    min-width: 1.125rem;
    height: 1.125rem;
    border-radius: 50%;
    border: 1px solid;
    background: var(--surface);
  }
  .line b {
    transform: translateX(-50%);
  }
  .axis {
    margin-top: 0.375rem;
  }
  .axis div {
    display: flex;
    justify-content: space-between;
    gap: 0.5rem;
  }
  .axis div span:last-child {
    text-align: right;
  }
  .compact .track {
    min-height: 0.875rem;
  }
  .compact .name {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .compact .span span {
    font-size: 0;
    line-height: 0.5rem;
    height: 0.5rem;
  }
  @container (width < 3rem) {
    .span span {
      font-size: 0;
    }
  }
</style>
