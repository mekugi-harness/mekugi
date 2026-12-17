export type FlowNode = { id: string; label: string; detail?: string | null };
export type FlowLink = { from: string; to: string; label?: string | null };
export type FlowDiagram = { title: string; layers: FlowNode[][]; links: FlowLink[] };
export type LineSeries = { label: string; values: number[] };
export type LineChart = {
  title: string;
  labels: string[];
  series: LineSeries[];
  xLabel?: string | null;
  unit?: string | null;
};

const object = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value);
const fields = (value: Record<string, unknown>, allowed: string[]) =>
  Object.keys(value).every((key) => allowed.includes(key));
const count = (value: unknown, min: number, max: number): value is unknown[] =>
  Array.isArray(value) && value.length >= min && value.length <= max;
const label = (value: unknown, max: number): value is string =>
  typeof value === "string" && !!value.trim() && value.length <= max;
const optional = (value: unknown, max: number) => value == null || label(value, max);

// Older or retained peers may send arbitrary extension props. Validate the
// rendering bounds separately from native model admission.
export function lineChartProps(props: unknown): props is LineChart {
  if (
    !object(props) ||
    !fields(props, ["title", "labels", "series", "xLabel", "unit"]) ||
    !label(props.title, 80) ||
    !optional(props.xLabel, 44) ||
    !optional(props.unit, 24) ||
    !count(props.labels, 2, 24) ||
    !props.labels.every((value) => label(value, 32)) ||
    !count(props.series, 1, 3)
  )
    return false;
  const labels = new Set<string>();
  const length = props.labels.length;
  return props.series.every((series) => {
    if (
      !object(series) ||
      !fields(series, ["label", "values"]) ||
      !label(series.label, 48) ||
      labels.has(series.label) ||
      !count(series.values, length, length) ||
      !series.values.every(
        (value) => typeof value === "number" && Number.isFinite(value) && Math.abs(value) <= 1e12,
      )
    )
      return false;
    labels.add(series.label);
    return true;
  });
}

export function flowDiagramProps(props: unknown): props is FlowDiagram {
  if (
    !object(props) ||
    !fields(props, ["title", "layers", "links"]) ||
    !label(props.title, 80) ||
    !count(props.layers, 2, 6) ||
    !count(props.links, 1, 24)
  )
    return false;
  const nodes = new Map<string, number>();
  for (const [index, layer] of props.layers.entries()) {
    if (!count(layer, 1, 3)) return false;
    for (const node of layer) {
      if (
        !object(node) ||
        !fields(node, ["id", "label", "detail"]) ||
        !label(node.id, 32) ||
        !/^[a-zA-Z0-9_-]+$/.test(node.id) ||
        nodes.has(node.id) ||
        !label(node.label, 64) ||
        !optional(node.detail, 120)
      )
        return false;
      nodes.set(node.id, index);
      if (nodes.size > 12) return false;
    }
  }
  const links = new Set<string>();
  return props.links.every((link) => {
    if (
      !object(link) ||
      !fields(link, ["from", "to", "label"]) ||
      typeof link.from !== "string" ||
      typeof link.to !== "string" ||
      !optional(link.label, 64)
    )
      return false;
    const from = nodes.get(link.from),
      to = nodes.get(link.to);
    const key = `${link.from}:${link.to}`;
    if (from == null || to == null || from >= to || links.has(key)) return false;
    links.add(key);
    return true;
  });
}
