import type { Graph } from "./model";

type Measure = (line: string, small: boolean) => number;
type Point = { x: number; y: number };
type Rect = Point & { width: number; height: number };
const graphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });
const words = new Intl.Segmenter(undefined, { granularity: "word" });

function wrap(text: string, limit: number, measure: Measure, small = false) {
  const lines: string[] = [];
  for (const paragraph of text.split(/\r?\n/)) {
    let line = "";
    for (const { segment: word } of words.segment(paragraph)) {
      if (line && measure(line + word, small) > limit) {
        lines.push(line.trimEnd());
        line = "";
      }
      if (!line && !word.trim()) continue;
      for (const { segment } of graphemes.segment(word)) {
        if (line && measure(line + segment, small) > limit) {
          lines.push(line);
          line = "";
        }
        line += segment;
      }
    }
    lines.push(line.trimEnd());
  }
  return lines;
}

// Work in flow and cross coordinates. Each gap owns a separate track
// per connector and each shortcut owns a rail outside all layers.
export function layout(graph: Graph, available: number, measure: Measure) {
  const right = graph.direction === "right";
  const point = (flow: number, cross: number) =>
    right ? { x: flow, y: cross } : { x: cross, y: flow };
  const span = (box: Rect) => (right ? box.height : box.width);
  const length = (box: Rect) => (right ? box.width : box.height);
  // Break cycles via DFS feedback-arc detection so cyclic graphs get stable
  // layer ranks while back-edges route cleanly along outer rails.
  const visitState = new Map<string, 0 | 1 | 2>();
  const backEdges = new Set<number>();
  const outgoingByNode = new Map<string, number[]>(graph.nodes.map((n) => [n.id, []]));
  const indeg = new Map<string, number>(graph.nodes.map((n) => [n.id, 0]));
  graph.edges.forEach((e, idx) => {
    outgoingByNode.get(e.from)!.push(idx);
    indeg.set(e.to, (indeg.get(e.to) ?? 0) + 1);
  });
  function dfs(id: string) {
    visitState.set(id, 1);
    for (const idx of outgoingByNode.get(id) ?? []) {
      const to = graph.edges[idx].to;
      const s = visitState.get(to) ?? 0;
      if (s === 1) {
        backEdges.add(idx);
      } else if (s === 0) {
        dfs(to);
      }
    }
    visitState.set(id, 2);
  }
  for (const n of graph.nodes) if ((indeg.get(n.id) ?? 0) === 0 && !visitState.get(n.id)) dfs(n.id);
  for (const n of graph.nodes) if (!visitState.get(n.id)) dfs(n.id);

  const forwardEdges = graph.edges.filter((_, idx) => !backEdges.has(idx));
  const ranks = new Map<string, number>();
  function rank(id: string): number {
    const known = ranks.get(id);
    if (known !== undefined) return known;
    const depth = Math.max(
      0,
      ...forwardEdges.filter((e) => e.to === id).map((e) => rank(e.from) + 1),
    );
    ranks.set(id, depth);
    return depth;
  }
  const layers = Array.from(
    { length: 1 + Math.max(...graph.nodes.map((n) => rank(n.id))) },
    (_, i) => graph.nodes.filter((n) => rank(n.id) === i),
  );
  const boxes = layers.map((layer) =>
    layer.map((node) => {
      const room = Math.floor((available - 26 - 16 * (layer.length - 1)) / layer.length);
      const cap = right ? 176 : Math.min(240, Math.max(88, room));
      const lines = wrap(node.label, cap - 24, measure);
      const role = node.role && node.role !== "normal" ? node.role : "";
      const degree = Math.max(
        graph.edges.filter((e) => e.from === node.id).length,
        graph.edges.filter((e) => e.to === node.id).length,
      );
      const ports = degree * 10 + 12;
      return {
        node,
        lines,
        role,
        x: 0,
        y: 0,
        flow: 0,
        cross: 0,
        width: Math.max(
          right ? 0 : ports,
          Math.min(128, cap),
          ...lines.map((line) => Math.ceil(measure(line, false)) + 24),
        ),
        height: Math.max(right ? ports : 0, 48, 20 + lines.length * 20 + (role ? 18 : 0)),
      };
    }),
  );
  const breadth = (row: Rect[]) => row.reduce((sum, b) => sum + span(b) + 16, -16);
  const edges = graph.edges.map((edge) => {
    const lines = edge.label ? wrap(edge.label, 132, measure, true) : [];
    const label = {
      lines,
      x: 0,
      y: 0,
      width: lines.length ? Math.ceil(Math.max(...lines.map((l) => measure(l, true)))) + 12 : 0,
      height: lines.length ? lines.length * 17 + 6 : 0,
    };
    return {
      edge,
      label,
      start: rank(edge.from),
      end: rank(edge.to),
      points: [] as Point[],
      rail: 0,
    };
  });
  const wide = Math.max(
    ...boxes.map(breadth),
    ...boxes.map((_, i) => breadth(edges.filter((e) => e.start === i).map((e) => e.label))),
  );
  let rail = wide + 16;
  for (const e of edges)
    if (e.end > e.start + 1 || e.end <= e.start) {
      e.rail = rail;
      rail += 14;
    }
  const topIncoming = edges.filter((e) => e.end === 0 && e.rail > 0);
  const rows = boxes.map((row, i) => {
    const outgoing = edges.filter((e) => e.start === i);
    const incoming = edges.filter((e) => e.end === i + 1 && e.rail > 0);
    return { row, outgoing, incoming };
  });
  const nodes = boxes.flat();
  const byId = new Map(nodes.map((b) => [b.node.id, b]));
  for (const row of boxes) {
    let cross = (wide - breadth(row)) / 2;
    for (const box of row) {
      box.cross = cross;
      cross += span(box) + 16;
    }
  }
  const port = (id: string, side: "from" | "to", route: (typeof edges)[number]) => {
    const node = byId.get(id)!;
    const group = edges.filter((e) => e.edge[side] === id);
    return node.cross + span(node) / 2 + (group.indexOf(route) - (group.length - 1) / 2) * 10;
  };
  const incomingFlow = new Map<(typeof edges)[number], number>();
  let flow = 0;
  if (topIncoming.length > 0) {
    for (const e of topIncoming) {
      incomingFlow.set(e, flow);
      flow += 10;
    }
    flow += 16;
  }
  for (const { row, outgoing, incoming } of rows) {
    const depth = Math.max(...row.map(length));
    for (const box of row) {
      box.flow = flow + (depth - length(box)) / 2;
      Object.assign(box, point(box.flow, box.cross));
    }
    flow += depth + 16;
    const labels = outgoing.map((e) => e.label);
    const band = Math.max(0, ...labels.map(length));
    let cross = (wide - breadth(labels)) / 2;
    const middle = flow + outgoing.length * 10 + band / 2;
    const targetTracks: number[] = [];
    for (const [i, e] of outgoing.entries()) {
      const source = byId.get(e.edge.from)!;
      let a = port(source.node.id, "from", e);
      const b = e.rail || port(e.edge.to, "to", e);
      // Without a label band, earlier target legs extend through later
      // source bends. Ports are 10px apart, so a 4px shift stays inside
      // this port's slot and cannot reach another target track.
      if (!band) {
        const conflict = targetTracks.find((track) => Math.abs(track - a) < 4);
        if (conflict !== undefined) a = conflict + (a < conflict ? -4 : 4);
        targetTracks.push(b);
      }
      const center = band ? cross + span(e.label) / 2 : b;
      const track = flow + i * 10;
      e.points.push(point(source.flow + length(source), a), point(track, a), point(track, center));
      if (band) {
        Object.assign(e.label, point(middle - length(e.label) / 2, cross));
        const exit = middle + band / 2 + 10 + i * 10;
        e.points.push(point(exit, center), point(exit, b));
      }
      cross += span(e.label) + 16;
    }
    flow += outgoing.length * 10 + (band ? band + 10 + outgoing.length * 10 : 0);
    for (const e of incoming) {
      incomingFlow.set(e, flow);
      flow += 10;
    }
    flow += 16;
  }
  for (const e of edges) {
    const arrival = incomingFlow.get(e);
    if (arrival !== undefined) {
      e.points.push(point(arrival, e.rail), point(arrival, port(e.edge.to, "to", e)));
    }
    e.points.push(point(byId.get(e.edge.to)!.flow, port(e.edge.to, "to", e)));
  }
  const rects = [...nodes, ...edges.map((e) => e.label)];
  const points = edges.flatMap((e) => e.points);
  return {
    nodes,
    edges,
    width: Math.ceil(Math.max(...rects.map((r) => r.x + r.width), ...points.map((p) => p.x))),
    height: Math.ceil(Math.max(...rects.map((r) => r.y + r.height), ...points.map((p) => p.y))),
  };
}
