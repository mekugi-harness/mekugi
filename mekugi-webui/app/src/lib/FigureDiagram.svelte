<script lang="ts">
  import type { DiagramFigure, DiagramNode } from "./figure";

  let { figure, selectedNode }: { figure: DiagramFigure; selectedNode?: string } = $props();

  const uid = $props.id();
  const arrowId = `mk-arrow-${uid}`;
  const arrowActiveId = `mk-arrow-active-${uid}`;

  let selectedId = $derived<string | null>(selectedNode ?? null);

  const layout = $derived.by(() => {
    const indeg = new Map<string, number>();
    const adj = new Map<string, string[]>();
    const level = new Map<string, number>();
    for (const n of figure.nodes) {
      indeg.set(n.id, 0);
      adj.set(n.id, []);
      level.set(n.id, 0);
    }
    for (const e of figure.edges) {
      adj.get(e.from)?.push(e.to);
      indeg.set(e.to, (indeg.get(e.to) ?? 0) + 1);
    }
    const queue: string[] = [];
    for (const [id, d] of indeg) {
      if (d === 0) queue.push(id);
    }
    while (queue.length > 0) {
      const u = queue.shift()!;
      const lu = level.get(u) ?? 0;
      for (const v of adj.get(u) ?? []) {
        if (lu + 1 > (level.get(v) ?? 0)) level.set(v, lu + 1);
        const next = (indeg.get(v) ?? 0) - 1;
        indeg.set(v, next);
        if (next === 0) queue.push(v);
      }
    }
    const cols: DiagramNode[][] = [];
    for (const n of figure.nodes) {
      const l = level.get(n.id) ?? 0;
      if (!cols[l]) cols[l] = [];
      cols[l].push(n);
    }
    const nodeW = 128;
    const nodeH = 44;
    const colGap = 52;
    const rowGap = 28;
    const padX = 18;
    const padY = 22;
    const maxRows = Math.max(1, ...cols.map((c) => c.length));
    const totalW = Math.max(
      320,
      padX * 2 + cols.length * nodeW + Math.max(0, cols.length - 1) * colGap,
    );
    const totalH = Math.max(140, padY * 2 + maxRows * nodeH + Math.max(0, maxRows - 1) * rowGap);
    const pos = new Map<string, { x: number; y: number; col: number }>();
    const colMinY = new Map<number, number>();
    cols.forEach((colNodes, ci) => {
      const colH = colNodes.length * nodeH + Math.max(0, colNodes.length - 1) * rowGap;
      const startY = (totalH - colH) / 2;
      colMinY.set(ci, startY);
      colNodes.forEach((n, ri) => {
        pos.set(n.id, {
          x: padX + ci * (nodeW + colGap),
          y: startY + ri * (nodeH + rowGap),
          col: ci,
        });
      });
    });
    const edgeGroups = new Map<string, Map<string, number[]>>();
    figure.edges.forEach((e, ei) => {
      let byTo = edgeGroups.get(e.from);
      if (!byTo) {
        byTo = new Map<string, number[]>();
        edgeGroups.set(e.from, byTo);
      }
      let list = byTo.get(e.to);
      if (!list) {
        list = [];
        byTo.set(e.to, list);
      }
      list.push(ei);
    });
    const edgeLane = new Map<number, { index: number; count: number }>();
    for (const byTo of edgeGroups.values()) {
      for (const indices of byTo.values()) {
        indices.forEach((ei, index) => {
          edgeLane.set(ei, { index, count: indices.length });
        });
      }
    }
    const skipClearance = 28;
    const parallelSkipStep = 24;
    const parallelLaneStep = 40;
    const labelHalfH = 8;
    const labelGap = 12;
    const minLabelStep = 20;
    const minViewTop = 10;
    const minViewBottom = 10;
    const gapLabels = new Map<string, Array<{ ei: number; baseLy: number }>>();
    figure.edges.forEach((e, ei) => {
      if (!e.label) return;
      const a = pos.get(e.from);
      const b = pos.get(e.to);
      if (!a || !b || b.col - a.col > 1) return;
      const lane = edgeLane.get(ei) ?? { index: 0, count: 1 };
      const y1 = a.y + nodeH / 2;
      const y2 = b.y + nodeH / 2;
      const laneOffset = lane.index - (lane.count - 1) / 2;
      const ctrlDelta = laneOffset * parallelLaneStep;
      const midY = (y1 + y2) / 2 + 0.75 * ctrlDelta;
      const baseLy = lane.count > 1 ? midY : midY - 12;
      const key = String(a.col) + ":" + String(b.col);
      let list = gapLabels.get(key);
      if (!list) {
        list = [];
        gapLabels.set(key, list);
      }
      list.push({ ei, baseLy });
    });
    const edgeLabelY = new Map<number, number>();
    for (const list of gapLabels.values()) {
      list.sort((u, v) => u.baseLy - v.baseLy);
      const adjusted = list.map((item) => item.baseLy);
      for (let i = 1; i < adjusted.length; i++) {
        if (adjusted[i] < adjusted[i - 1] + minLabelStep) {
          adjusted[i] = adjusted[i - 1] + minLabelStep;
        }
      }
      const baseAvg = list.reduce((acc, item) => acc + item.baseLy, 0) / list.length;
      const adjAvg = adjusted.reduce((acc, y) => acc + y, 0) / adjusted.length;
      const shift = baseAvg - adjAvg;
      list.forEach((item, i) => {
        edgeLabelY.set(item.ei, adjusted[i] + shift);
      });
    }
    let minRequiredY = 0;
    let maxRequiredY = totalH;
    figure.edges.forEach((e, ei) => {
      const a = pos.get(e.from);
      const b = pos.get(e.to);
      if (!a || !b) return;
      const lane = edgeLane.get(ei) ?? { index: 0, count: 1 };
      if (Math.abs(b.col - a.col) > 1) {
        const lo = Math.min(a.col, b.col);
        const hi = Math.max(a.col, b.col);
        let minObstacleY = Math.min(a.y, b.y);
        for (let ci = lo + 1; ci < hi; ci++) {
          const top = colMinY.get(ci);
          if (top !== undefined && top < minObstacleY) minObstacleY = top;
        }
        const peakY = minObstacleY - skipClearance - lane.index * parallelSkipStep;
        const edgeTop = e.label ? peakY - labelGap - labelHalfH : peakY - 4;
        if (edgeTop < minRequiredY) minRequiredY = edgeTop;
      } else {
        const y1 = a.y + nodeH / 2;
        const y2 = b.y + nodeH / 2;
        const laneOffset = lane.index - (lane.count - 1) / 2;
        const ctrlDelta = laneOffset * parallelLaneStep;
        let edgeTop = Math.min(y1, y1 + ctrlDelta, y2 + ctrlDelta, y2) - 4;
        let edgeBottom = Math.max(y1, y1 + ctrlDelta, y2 + ctrlDelta, y2) + 4;
        if (e.label) {
          const midY = (y1 + y2) / 2 + 0.75 * ctrlDelta;
          const ly = edgeLabelY.get(ei) ?? (lane.count > 1 ? midY : midY - 12);
          edgeTop = Math.min(edgeTop, ly - labelHalfH);
          edgeBottom = Math.max(edgeBottom, ly + labelHalfH);
        }
        if (edgeTop < minRequiredY) minRequiredY = edgeTop;
        if (edgeBottom > maxRequiredY) maxRequiredY = edgeBottom;
      }
    });
    const extraTop = Math.max(0, minViewTop - minRequiredY);
    const extraBottom = maxRequiredY > totalH ? maxRequiredY - totalH + minViewBottom : 0;
    if (extraTop > 0) {
      for (const p of pos.values()) {
        p.y += extraTop;
      }
      for (const [ci, top] of colMinY) {
        colMinY.set(ci, top + extraTop);
      }
      for (const [ei, ly] of edgeLabelY) {
        edgeLabelY.set(ei, ly + extraTop);
      }
    }
    const nodeById = new Map(figure.nodes.map((n) => [n.id, n]));
    return {
      nodeW,
      nodeH,
      colGap,
      totalW,
      totalH: totalH + extraTop + extraBottom,
      pos,
      colMinY,
      nodeById,
      edgeLane,
      edgeLabelY,
      skipClearance,
      parallelSkipStep,
      parallelLaneStep,
      labelGap,
    };
  });

  const activeNode = $derived(selectedId ? (layout.nodeById.get(selectedId) ?? null) : null);
  const connected = $derived.by(() => {
    if (!selectedId) return { incoming: [], outgoing: [] };
    return {
      incoming: figure.edges.filter((e) => e.to === selectedId),
      outgoing: figure.edges.filter((e) => e.from === selectedId),
    };
  });

  function edgePath(
    fromId: string,
    toId: string,
    edgeIndex: number,
  ): { d: string; lx: number; ly: number } {
    const a = layout.pos.get(fromId)!;
    const b = layout.pos.get(toId)!;
    const lane = layout.edgeLane.get(edgeIndex) ?? { index: 0, count: 1 };
    const x1 = a.x + layout.nodeW;
    const y1 = a.y + layout.nodeH / 2;
    const x2 = b.x;
    const y2 = b.y + layout.nodeH / 2;
    const skip = b.col - a.col > 1;
    if (skip) {
      const lo = Math.min(a.col, b.col);
      const hi = Math.max(a.col, b.col);
      let minObstacleY = Math.min(a.y, b.y);
      for (let ci = lo + 1; ci < hi; ci++) {
        const top = layout.colMinY.get(ci);
        if (top !== undefined && top < minObstacleY) minObstacleY = top;
      }
      const laneY = minObstacleY - layout.skipClearance - lane.index * layout.parallelSkipStep;
      const gx1 = x1 + layout.colGap / 2;
      const gx2 = x2 - layout.colGap / 2;
      const r1 = Math.max(0, Math.min(12, Math.abs(y1 - laneY) / 2, (gx1 - x1) / 2));
      const r2 = Math.max(0, Math.min(12, Math.abs(y2 - laneY) / 2, (x2 - gx2) / 2));
      const d = [
        "M",
        x1,
        y1,
        "L",
        gx1 - r1,
        y1,
        "Q",
        gx1,
        y1,
        gx1,
        y1 - r1,
        "L",
        gx1,
        laneY + r1,
        "Q",
        gx1,
        laneY,
        gx1 + r1,
        laneY,
        "L",
        gx2 - r2,
        laneY,
        "Q",
        gx2,
        laneY,
        gx2,
        laneY + r2,
        "L",
        gx2,
        y2 - r2,
        "Q",
        gx2,
        y2,
        gx2 + r2,
        y2,
        "L",
        x2,
        y2,
      ].join(" ");
      return {
        d,
        lx: (gx1 + gx2) / 2,
        ly: laneY - layout.labelGap,
      };
    }
    const midX = (x1 + x2) / 2;
    const laneOffset = lane.index - (lane.count - 1) / 2;
    const ctrlDelta = laneOffset * layout.parallelLaneStep;
    const midY = (y1 + y2) / 2 + 0.75 * ctrlDelta;
    return {
      d:
        "M " +
        x1 +
        " " +
        y1 +
        " C " +
        midX +
        " " +
        (y1 + ctrlDelta) +
        ", " +
        midX +
        " " +
        (y2 + ctrlDelta) +
        ", " +
        x2 +
        " " +
        y2,
      lx: midX,
      ly: layout.edgeLabelY.get(edgeIndex) ?? (lane.count > 1 ? midY : midY - 12),
    };
  }

  function pillWidth(label: string): number {
    return Math.max(28, label.length * 6.2 + 12);
  }

  function selectNode(id: string) {
    selectedId = selectedId === id ? null : id;
  }

  const labelOf = (id: string) => layout.nodeById.get(id)?.label ?? id;
</script>

<div class="space-y-2">
  <div class="overflow-x-auto rounded border border-border/60 bg-ground/40 p-2">
    <svg
      class="block max-w-none mx-auto"
      width={layout.totalW}
      height={layout.totalH}
      viewBox="0 0 {layout.totalW} {layout.totalH}"
      role="group"
      aria-label={figure.title + " directed diagram"}
    >
      <defs>
        <marker
          id={arrowId}
          viewBox="0 0 10 10"
          refX="9"
          refY="5"
          markerWidth="6"
          markerHeight="6"
          orient="auto-start-reverse"
        >
          <path d="M 0 1 L 10 5 L 0 9 z" fill="var(--control)" />
        </marker>
        <marker
          id={arrowActiveId}
          viewBox="0 0 10 10"
          refX="9"
          refY="5"
          markerWidth="6"
          markerHeight="6"
          orient="auto-start-reverse"
        >
          <path d="M 0 1 L 10 5 L 0 9 z" fill="var(--accent)" />
        </marker>
      </defs>

      {#each figure.edges as e, ei (ei)}
        {@const active = selectedId === e.from || selectedId === e.to}
        {@const dimmed = selectedId !== null && !active}
        {@const p = edgePath(e.from, e.to, ei)}
        <path
          d={p.d}
          fill="none"
          stroke={active ? "var(--accent)" : "var(--control)"}
          stroke-width={active ? 2 : 1.4}
          stroke-opacity={dimmed ? 0.25 : 1}
          marker-end={active ? `url(#${arrowActiveId})` : `url(#${arrowId})`}
        />
        {#if e.label}
          {@const pw = pillWidth(e.label)}
          <g>
            <rect
              x={p.lx - pw / 2}
              y={p.ly - 8}
              width={pw}
              height="16"
              rx="4"
              fill="var(--surface)"
              stroke={active ? "var(--accent)" : "var(--border)"}
              stroke-width="0.9"
            />
            <text
              x={p.lx}
              y={p.ly + 3.5}
              text-anchor="middle"
              font-size="10"
              fill={active ? "var(--accent-ink)" : "var(--muted)"}
            >
              {e.label}
            </text>
          </g>
        {/if}
      {/each}

      {#each figure.nodes as n (n.id)}
        {@const p = layout.pos.get(n.id)!}
        {@const isSelected = selectedId === n.id}
        {@const isNeighbor =
          selectedId !== null &&
          figure.edges.some(
            (e) =>
              (e.from === selectedId && e.to === n.id) || (e.to === selectedId && e.from === n.id),
          )}
        {@const dimmed = selectedId !== null && !isSelected && !isNeighbor}
        <g
          role="button"
          tabindex="0"
          aria-pressed={isSelected}
          aria-label={n.label}
          class="cursor-pointer focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
          onclick={() => selectNode(n.id)}
          onkeydown={(ev) => {
            if (ev.key === "Enter" || ev.key === " ") {
              ev.preventDefault();
              selectNode(n.id);
            }
          }}
        >
          <rect
            x={p.x}
            y={p.y}
            width={layout.nodeW}
            height={layout.nodeH}
            rx="7"
            fill={isSelected ? "var(--accent-tint)" : "var(--surface)"}
            stroke={isSelected ? "var(--accent)" : isNeighbor ? "var(--kind-run)" : "var(--border)"}
            stroke-opacity={dimmed ? 0.45 : 1}
            stroke-width={isSelected ? 2 : 1.2}
          />
          <foreignObject x={p.x + 6} y={p.y} width={layout.nodeW - 12} height={layout.nodeH}>
            <div
              class="flex h-full items-center justify-center text-center text-xs font-medium text-ink"
            >
              <span class="line-clamp-2" title={n.label}>{n.label}</span>
            </div>
          </foreignObject>
        </g>
      {/each}
    </svg>
  </div>

  {#if activeNode}
    <div class="rounded border border-border bg-surface px-2.5 py-1.5 text-xs" data-diagram-detail>
      <div class="font-medium text-ink">{activeNode.label}</div>
      {#if activeNode.detail}
        <p class="mt-0.5 text-muted">{activeNode.detail}</p>
      {/if}
      <div class="mt-1 flex flex-wrap gap-x-4 gap-y-0.5 text-muted">
        {#if connected.incoming.length > 0}
          <span>
            <span class="font-semibold text-ink">From:</span>
            {connected.incoming
              .map((e) => (e.label ? labelOf(e.from) + " (" + e.label + ")" : labelOf(e.from)))
              .join(", ")}
          </span>
        {/if}
        {#if connected.outgoing.length > 0}
          <span>
            <span class="font-semibold text-ink">To:</span>
            {connected.outgoing
              .map((e) => (e.label ? labelOf(e.to) + " (" + e.label + ")" : labelOf(e.to)))
              .join(", ")}
          </span>
        {/if}
      </div>
    </div>
  {:else}
    <p class="text-xs text-muted">Select a node to inspect its connections.</p>
  {/if}
</div>
