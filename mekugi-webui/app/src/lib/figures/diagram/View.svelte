<script lang="ts">
  import { panFigure } from "../pan";
  import { onMount } from "svelte";
  import type { Model } from "./model";
  import { layout } from "./layout";
  let { model, preview, selectedNode }: { model: Model; preview: boolean; selectedNode?: string } =
    $props();
  const uid = $props.id();
  let host: HTMLDivElement;
  let width = $state(0);
  let expanded = $state(false);
  let selected = $derived(selectedNode);
  let measure = $state<Parameters<typeof layout>[2]>();
  onMount(() => {
    const ctx = document.createElement("canvas").getContext("2d")!;
    const family = getComputedStyle(host).fontFamily;
    function refresh() {
      measure = (line, small) => {
        ctx.font = small ? "400 13px " + family : "600 14px " + family;
        return ctx.measureText(line).width;
      };
    }
    refresh();
    document.fonts.addEventListener("loadingdone", refresh);
    return () => document.fonts.removeEventListener("loadingdone", refresh);
  });
  const drawing = $derived(measure && !("error" in model) ? layout(model, width, measure) : null);
  const active = $derived(drawing?.nodes.find((b) => b.node.id === selected)?.node);
  const dense = $derived(drawing && (drawing.height > 494 || drawing.width + 26 > width));
  const name = (id: string) => drawing?.nodes.find((b) => b.node.id === id)?.node.label;
</script>

<div bind:this={host} bind:clientWidth={width}>
  {#if "error" in model}
    <p>{model.error}</p>
  {:else if drawing}
    <div class="flex flex-wrap items-center justify-between gap-1 text-xs text-muted">
      <span>{model.nodes.length} nodes · {model.edges.length} connections</span>
      {#if dense && !preview}<button
          type="button"
          class="min-h-11 rounded px-2 font-medium text-accent-ink hover:bg-accent-tint"
          aria-expanded={expanded}
          onclick={() => (expanded = !expanded)}>{expanded ? "Collapse" : "Expand diagram"}</button
        >{/if}
    </div>
    <div
      class="overflow-auto rounded-lg bg-ground/40"
      use:panFigure
      class:cursor-grab={drawing.width + 26 > width || (!expanded && dense)}
      class:compact={!expanded}
      role="group"
      aria-label={model.title + " directed diagram"}
    >
      <div
        class="relative mx-auto"
        inert={preview}
        style:width={drawing.width + 24 + "px"}
        style:height={drawing.height + 24 + "px"}
      >
        <svg
          class="absolute overflow-visible"
          style="left:12px;top:12px"
          width={drawing.width}
          height={drawing.height}
          aria-hidden="true"
        >
          <defs
            ><marker
              id={uid}
              viewBox="0 0 10 10"
              refX="9"
              refY="5"
              markerWidth="5"
              markerHeight="5"
              orient="auto"><path d="M0 0L10 5L0 10Z" fill="var(--muted)" /></marker
            ></defs
          >
          {#each drawing.edges as { edge, points }, i (i)}
            <polyline
              points={points.map((p) => p.x + "," + p.y).join(" ")}
              fill="none"
              stroke={selected === edge.from || selected === edge.to
                ? "var(--accent-ink)"
                : "var(--muted)"}
              stroke-width="1.6"
              stroke-dasharray={edge.style === "dashed" ? "5 4" : undefined}
              marker-end={"url(#" + uid + ")"}
            />
          {/each}
        </svg>
        {#each drawing.edges as { label }, i (i)}
          {#if label.lines.length}
            <span
              aria-hidden="true"
              class="absolute rounded bg-surface text-center text-ink"
              style="left:{label.x + 12}px;top:{label.y +
                12}px;width:{label.width}px;font:400 13px/17px var(--font-sans);padding:3px;white-space:pre"
              >{label.lines.join("\n")}</span
            >
          {/if}
        {/each}
        {#each drawing.nodes as { node, lines, role, width: w, height, x, y }, i (node.id)}
          <span hidden id={uid + "-node-" + i}>{[role, node.tone].filter(Boolean).join(", ")}</span>
          <button
            type="button"
            class="node"
            data-tone={node.tone}
            aria-pressed={selected === node.id}
            aria-label={node.label}
            aria-describedby={uid + "-node-" + i}
            style="left:{x + 12}px;top:{y + 12}px;width:{w}px;height:{height}px"
            onclick={() => (selected = selected === node.id ? undefined : node.id)}
          >
            {#if role}<span
                class="block font-normal capitalize"
                style="font-size:12px;line-height:18px">{role}</span
              >{/if}
            <span class="whitespace-pre">{lines.join("\n")}</span>
          </button>
        {/each}
      </div>
    </div>
    {#if preview || (expanded && dense)}
      <ul class={preview ? "sr-only" : "mt-2 text-sm text-muted"}>
        {#if preview}
          {#each model.nodes as node (node.id)}
            <li>{node.label}{node.detail ? ": " + node.detail : ""}</li>
          {/each}
        {/if}
        {#each model.edges as edge, i (i)}
          <li>
            {name(edge.from)}
            {edge.style === "dashed" ? "⇢" : "→"}
            {name(edge.to)}{edge.label ? " · " + edge.label : ""}
          </li>
        {/each}
      </ul>
    {/if}
    {#if !preview}
      <div aria-live="polite" class="mt-2 text-sm">
        {#if active}
          <div data-diagram-detail>
            <strong>{active.label}</strong>
            {#if active.detail}<p>{active.detail}</p>{/if}
            {#each ["from", "to"] as side (side)}
              {@const links = model.edges.filter(
                (e) => (side === "from" ? e.to : e.from) === active?.id,
              )}
              <p class="text-muted">
                {side === "from" ? "Incoming" : "Outgoing"}: {links
                  .map((e) =>
                    [
                      name(side === "from" ? e.from : e.to),
                      e.label,
                      e.style === "dashed" ? "dashed" : "",
                    ]
                      .filter(Boolean)
                      .join(" · "),
                  )
                  .join(", ") || "None"}
              </p>
            {/each}
          </div>
        {:else}<p class="text-xs text-muted">Select a node to inspect its connections.</p>{/if}
      </div>
    {/if}
  {/if}
</div>

<style>
  .compact {
    max-height: 520px;
  }
  .node {
    position: absolute;
    background: var(--raised);
    color: var(--text);
    border-radius: 10px;
    font: 600 14px/20px var(--font-sans);
    text-align: center;
    scroll-margin: 12px;
  }
  .node[data-tone="positive"] {
    color: var(--positive);
  }
  .node[data-tone="negative"] {
    color: var(--negative);
  }
  .node[data-tone="accent"] {
    color: var(--accent-ink);
  }
  .node[data-tone="warning"] {
    color: var(--pill-warning-ink);
  }
  .node:hover,
  .node[aria-pressed="true"] {
    background: var(--accent-tint);
    color: var(--accent-ink);
  }
</style>
