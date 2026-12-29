import type { DiagramNode, DiagramEdge, ParsedFigure } from "../../figure";

const roles = ["normal", "decision", "outcome"] as const;
const tones = ["neutral", "accent", "positive", "warning", "negative"] as const;
const directions = ["auto", "down", "right"] as const;
const styles = ["solid", "dashed"] as const;

export type Graph = {
  title: string;
  direction?: (typeof directions)[number];
  nodes: (DiagramNode & { role?: (typeof roles)[number]; tone?: (typeof tones)[number] })[];
  edges: (DiagramEdge & { style?: (typeof styles)[number] })[];
};
export type Model = { family: "diagram" } & (Graph | { error: string });

function option<T extends string>(choices: readonly T[], value: unknown): value is T | undefined {
  return value === undefined || choices.some((choice) => choice === value);
}

// Base parsing has checked node/edge references and preserved ID whitespace.
export function parse(data: Record<string, unknown>, base: ParsedFigure): Model {
  const invalid = { family: "diagram", error: "Invalid diagram data" } as const;
  if (
    base.kind !== "diagram" ||
    base.nodes.length > 24 ||
    base.edges.length > 48 ||
    !option(directions, data.direction) ||
    !Array.isArray(data.nodes) ||
    !Array.isArray(data.edges)
  )
    return invalid;
  const nodes: Graph["nodes"] = [],
    edges: Graph["edges"] = [];
  for (const [i, node] of base.nodes.entries()) {
    const { tone, role } = data.nodes[i];
    if (!option(tones, tone) || !option(roles, role)) return invalid;
    nodes.push({ ...node, tone, role });
  }
  for (const [i, edge] of base.edges.entries()) {
    const { style } = data.edges[i];
    if (!option(styles, style)) return invalid;
    edges.push({ ...edge, style });
  }
  return { family: "diagram", title: String(data.title), direction: data.direction, nodes, edges };
}
