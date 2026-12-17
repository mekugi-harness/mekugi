<script lang="ts">
  import type { UIElement } from "@json-render/core";
  import type { FlowDiagram, FlowNode } from "./transcript-visual";

  let { element }: { element: UIElement } = $props();
  const flow = $derived(element.props as unknown as FlowDiagram);
  const width = 1000,
    rowHeight = 72,
    rowGap = 30,
    colGap = 40,
    nodeGap = 8;
  const verticalHeight = $derived(flow.layers.length * (rowHeight + rowGap) - rowGap);
  const horizontalHeight = $derived(
    Math.max(...flow.layers.map((layer) => layer.length)) * (rowHeight + nodeGap) - nodeGap,
  );
  const columnWidth = $derived((width - colGap * (flow.layers.length - 1)) / flow.layers.length);
  const positions = $derived(
    new Map(
      flow.layers.flatMap((layer, row) =>
        layer.map(
          (node, index) =>
            [
              node.id,
              {
                node,
                vx: (width * (index + 0.5)) / layer.length,
                vy: row * (rowHeight + rowGap),
                hx: row * (columnWidth + colGap),
                hy: horizontalHeight / 2 + (index - (layer.length - 1) / 2) * (rowHeight + nodeGap),
              },
            ] as const,
        ),
      ),
    ),
  );
  const connections = $derived(
    flow.links.map((link) => ({
      ...link,
      fromNode: positions.get(link.from)!,
      toNode: positions.get(link.to)!,
    })),
  );
  const arrow = $props.id();
</script>

{#snippet nodeBox(node: FlowNode)}
  <li
    class="flex h-[72px] min-w-0 flex-col justify-center rounded-card border border-rule bg-raised px-2 py-1 sm:px-3"
  >
    <span class="line-clamp-2 text-sm leading-5 font-semibold wrap-anywhere" title={node.label}
      >{node.label}</span
    >
    {#if node.detail}<span
        class="line-clamp-2 text-small wrap-anywhere text-muted"
        title={node.detail}>{node.detail}</span
      >{/if}
  </li>
{/snippet}

{#snippet edges(horizontal: boolean)}
  {@const marker = arrow + (horizontal ? "-horizontal" : "-vertical")}
  <svg
    aria-hidden="true"
    class="pointer-events-none absolute inset-0 h-full w-full text-accent-ink"
    viewBox="0 0 {width} {horizontal ? horizontalHeight : verticalHeight}"
    preserveAspectRatio="none"
  >
    <defs>
      <marker id={marker} markerWidth="7" markerHeight="7" refX="6" refY="3.5" orient="auto">
        <path d="M0 0 L7 3.5 L0 7 Z" fill="currentColor" />
      </marker>
    </defs>
    {#each connections as { fromNode, toNode }}
      {@const start = horizontal ? fromNode.hx + columnWidth : fromNode.vy + rowHeight}
      {@const bend = start + (horizontal ? colGap : rowGap) / 2}
      <path
        d={horizontal
          ? `M ${start} ${fromNode.hy} H ${bend} V ${toNode.hy} H ${toNode.hx - 4}`
          : `M ${fromNode.vx} ${start} V ${bend} H ${toNode.vx} V ${toNode.vy - 2}`}
        fill="none"
        stroke="currentColor"
        stroke-width="1.5"
        vector-effect="non-scaling-stroke"
        marker-end="url(#{marker})"
      />
    {/each}
  </svg>
{/snippet}

<figure data-visualization="flow" class="@container grid min-w-0 gap-3 rounded-2xl bg-ground p-4">
  <figcaption class="font-semibold wrap-anywhere">{flow.title}</figcaption>
  <div class="relative grid gap-[30px] @min-[38rem]:hidden" data-visual-layout="vertical">
    {@render edges(false)}
    {#each flow.layers as layer}
      <ul
        class="relative grid h-[72px] gap-2"
        style:grid-template-columns="repeat({layer.length}, minmax(0, 1fr))"
      >
        {#each layer as node (node.id)}{@render nodeBox(node)}{/each}
      </ul>
    {/each}
  </div>
  <div
    class="relative hidden gap-[4%] @min-[38rem]:grid"
    data-visual-layout="horizontal"
    style:grid-template-columns="repeat({flow.layers.length}, minmax(0, 1fr))"
  >
    {@render edges(true)}
    {#each flow.layers as layer}
      <ul class="relative grid content-center gap-2">
        {#each layer as node (node.id)}{@render nodeBox(node)}{/each}
      </ul>
    {/each}
  </div>
  <details class="min-w-0">
    <summary class="flex min-h-11 cursor-pointer items-center text-sm font-medium text-accent-ink">
      Show connections
    </summary>
    <ul class="grid gap-2 text-sm text-muted">
      {#each connections as { fromNode, toNode, label }}
        <li class="wrap-anywhere">
          <strong class="font-medium text-ink">{fromNode.node.label}</strong>
          <span aria-hidden="true"> → </span><span class="sr-only"> to </span>
          <strong class="font-medium text-ink">{toNode.node.label}</strong>
          {#if label}<span> · {label}</span>{/if}
        </li>
      {/each}
      {#each flow.layers.flat() as node (node.id)}
        {#if node.detail}
          <li class="wrap-anywhere">
            <strong class="font-medium text-ink">{node.label}:</strong>
            {node.detail}
          </li>
        {/if}
      {/each}
    </ul>
  </details>
</figure>
