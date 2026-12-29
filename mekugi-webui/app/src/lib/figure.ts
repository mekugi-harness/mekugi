import * as cards from "./figures/cards/model";
import * as diagram from "./figures/diagram/model";
import * as measurements from "./figures/measurements/model";
import * as pr from "./figures/pr/model";
import * as report from "./figures/report/model";
import * as status from "./figures/status/model";
import * as steps from "./figures/steps/model";
import * as timeline from "./figures/timeline/model";
import * as ui from "./figures/ui/model";
import {
  isRecord,
  isCell,
  maxFigureBytes,
  parseSources,
  type Source,
} from "./figures/shared/model";

type FamilyModel =
  | cards.Model
  | diagram.Model
  | measurements.Model
  | pr.Model
  | report.Model
  | status.Model
  | steps.Model
  | timeline.Model
  | ui.Model;
type FamilyFigure = {
  kind: "family";
  title: string;
  unit?: string;
  note?: string;
  version: 1;
  model: FamilyModel;
};
function parseFamily(data: Record<string, unknown>): FamilyModel | null {
  switch (data.type) {
    case "cards":
      return cards.parse(data);
    case "diagram":
      return diagram.parse(data, parseOriginal(data));
    case "bar":
    case "trend":
    case "metrics":
    case "ratings":
      return measurements.parse(data);
    case "pr":
      return pr.parse(data);
    case "report":
      return report.parse(data, parseRecord);
    case "table":
    case "status":
      return status.parse(data);
    case "steps":
      return steps.parse(data);
    case "timeline":
      return timeline.parse(data);
    default:
      return null;
  }
}

export type FigureCell = string | number | boolean | null;

export type BarFigure = {
  kind: "bar";
  version: 1;
  title: string;
  unit?: string;
  note?: string;
  items: Array<{ label: string; value: number }>;
};

export type TableFigure = {
  kind: "table";
  version: 1;
  title: string;
  unit?: string;
  note?: string;
  columns: string[];
  rows: FigureCell[][];
};

export type TrendSeries = {
  name: string;
  values: number[];
};

export type TrendFigure = {
  kind: "trend";
  version: 1;
  title: string;
  unit?: string;
  note?: string;
  labels: string[];
  series: TrendSeries[];
};

export type DiagramNode = {
  id: string;
  label: string;
  detail?: string;
};

export type DiagramEdge = {
  from: string;
  to: string;
  label?: string;
};

export type DiagramFigure = {
  kind: "diagram";
  version: 1;
  title: string;
  unit?: string;
  note?: string;
  nodes: DiagramNode[];
  edges: DiagramEdge[];
};

export type FallbackFigure = {
  kind: "fallback";
  title?: string;
  message: string;
};

export type ParsedFigure =
  | ((BarFigure | TableFigure | TrendFigure | DiagramFigure | FamilyFigure) & {
      sources?: Source[];
    })
  | FallbackFigure;

const cleanText = (v: unknown): string | undefined =>
  typeof v === "string" && v.trim().length > 0 ? v.trim() : undefined;

const nonBlankId = (v: unknown): string | undefined =>
  typeof v === "string" && v.trim().length > 0 ? v : undefined;

function isAcyclic(nodes: DiagramNode[], edges: DiagramEdge[]): boolean {
  const indegree = new Map<string, number>();
  const adj = new Map<string, string[]>();
  for (const n of nodes) {
    indegree.set(n.id, 0);
    adj.set(n.id, []);
  }
  for (const e of edges) {
    adj.get(e.from)!.push(e.to);
    indegree.set(e.to, (indegree.get(e.to) ?? 0) + 1);
  }
  const queue: string[] = [];
  for (const [id, deg] of indegree) {
    if (deg === 0) queue.push(id);
  }
  let visited = 0;
  while (queue.length > 0) {
    const u = queue.shift()!;
    visited += 1;
    for (const v of adj.get(u) ?? []) {
      const next = (indegree.get(v) ?? 0) - 1;
      indegree.set(v, next);
      if (next === 0) queue.push(v);
    }
  }
  return visited === nodes.length;
}

export function parseFigure(raw: string): ParsedFigure {
  if (raw.length > maxFigureBytes || new TextEncoder().encode(raw).length > maxFigureBytes)
    return { kind: "fallback", message: "Figure exceeds 64 KiB" };
  let data: unknown;
  try {
    data = JSON.parse(raw);
  } catch {
    return { kind: "fallback", message: "Figure unavailable (invalid payload)" };
  }
  if (!isRecord(data)) {
    return { kind: "fallback", message: "Figure unavailable (invalid payload)" };
  }
  // Only a top-level payload may create local state. Reports and composed
  // figures both use parseRecord for their non-interactive leaf schema.
  if (data.type === "ui") {
    const model = ui.parse(data, parseRecord);
    return model
      ? { kind: "family", title: cleanText(data.title) ?? "", version: 1, model }
      : { kind: "fallback", message: "Unsupported or invalid interactive view" };
  }
  return parseRecord(data);
}

function parseRecord(data: Record<string, unknown>): ParsedFigure {
  const title = cleanText(data.title);
  const unit = cleanText(data.unit);
  const note = cleanText(data.note);
  const version = data.version === undefined ? 1 : data.version;
  if (version !== 1) {
    return {
      kind: "fallback",
      title,
      message:
        "Unsupported figure schema v" + (typeof version === "number" ? String(version) : "unknown"),
    };
  }
  const sources = parseSources(data.sources);
  if (!sources) return { kind: "fallback", title, message: "Invalid figure data" };
  if (
    (data.type === "bar" ||
      data.type === "table" ||
      data.type === "trend" ||
      data.type === "diagram") &&
    data.sources === undefined &&
    !hasExtendedFields(data)
  ) {
    return parseOriginal(data, title, unit, note);
  }
  if (!title) return { kind: "fallback", title, message: "Invalid figure data" };
  const model = parseFamily(data);
  if (model) return { kind: "family", model, title, unit, note, version: 1, sources };
  const parsed = parseOriginal(data, title, unit, note);
  return parsed.kind === "fallback" ? parsed : { ...parsed, version: 1, sources };
}
function hasExtendedFields(data: Record<string, unknown>): boolean {
  const raw = JSON.stringify(data);
  return /"(?:better|delta|display|interpretations?|labels|series|meter|direction|role|tone|style|layout|kind)"\s*:/.test(
    raw,
  );
}
function parseOriginal(
  data: Record<string, unknown>,
  title?: string,
  unit?: string,
  note?: string,
): ParsedFigure {
  if (data.type === "bar" && Array.isArray(data.items) && data.items.length > 0) {
    const items: Array<{ label: string; value: number }> = [];
    for (const item of data.items) {
      if (
        !isRecord(item) ||
        typeof item.label !== "string" ||
        !item.label.trim() ||
        typeof item.value !== "number" ||
        !Number.isFinite(item.value)
      ) {
        return { kind: "fallback", title, message: "Invalid bar figure data" };
      }
      items.push({ label: item.label, value: item.value });
    }
    return { kind: "bar", version: 1, title: title ?? "Figure", unit, note, items };
  }
  if (
    data.type === "table" &&
    Array.isArray(data.columns) &&
    data.columns.length > 0 &&
    data.columns.every((c) => typeof c === "string" && c.trim().length > 0) &&
    Array.isArray(data.rows) &&
    data.rows.length > 0
  ) {
    const width = data.columns.length;
    const rows: FigureCell[][] = [];
    for (const row of data.rows) {
      if (!Array.isArray(row) || row.length !== width || !row.every(isCell)) {
        return { kind: "fallback", title, message: "Invalid table figure data" };
      }
      rows.push(row);
    }
    return {
      kind: "table",
      version: 1,
      title: title ?? "Figure",
      unit,
      note,
      columns: data.columns,
      rows,
    };
  }
  if (
    data.type === "trend" &&
    Array.isArray(data.labels) &&
    data.labels.length > 0 &&
    data.labels.every((l) => typeof l === "string" && l.trim().length > 0) &&
    Array.isArray(data.series) &&
    data.series.length > 0
  ) {
    const expected = data.labels.length;
    const series: TrendSeries[] = [];
    for (const s of data.series) {
      if (
        !isRecord(s) ||
        typeof s.name !== "string" ||
        !s.name.trim() ||
        !Array.isArray(s.values) ||
        s.values.length !== expected ||
        !s.values.every((v) => typeof v === "number" && Number.isFinite(v))
      ) {
        return { kind: "fallback", title, message: "Invalid trend figure data" };
      }
      series.push({ name: s.name.trim(), values: s.values });
    }
    return {
      kind: "trend",
      version: 1,
      title: title ?? "Figure",
      unit,
      note,
      labels: data.labels,
      series,
    };
  }
  if (
    data.type === "diagram" &&
    Array.isArray(data.nodes) &&
    data.nodes.length > 0 &&
    Array.isArray(data.edges)
  ) {
    const nodes: DiagramNode[] = [];
    const seenIds = new Set<string>();
    for (const n of data.nodes) {
      const id = isRecord(n) ? nonBlankId(n.id) : undefined;
      const label = isRecord(n) ? cleanText(n.label) : undefined;
      if (!id || !label || seenIds.has(id)) {
        return { kind: "fallback", title, message: "Invalid diagram node data" };
      }
      seenIds.add(id);
      const detail = isRecord(n) ? cleanText(n.detail) : undefined;
      nodes.push(detail ? { id, label, detail } : { id, label });
    }
    const edges: DiagramEdge[] = [];
    for (const e of data.edges) {
      const from = isRecord(e) ? nonBlankId(e.from) : undefined;
      const to = isRecord(e) ? nonBlankId(e.to) : undefined;
      if (!from || !to || from === to || !seenIds.has(from) || !seenIds.has(to)) {
        return { kind: "fallback", title, message: "Invalid diagram edge data" };
      }
      const label = isRecord(e) ? cleanText(e.label) : undefined;
      edges.push(label ? { from, to, label } : { from, to });
    }
    if (!isAcyclic(nodes, edges)) {
      return { kind: "fallback", title, message: "Diagram edges must form a DAG" };
    }
    return {
      kind: "diagram",
      version: 1,
      title: title ?? "Figure",
      unit,
      note,
      nodes,
      edges,
    };
  }
  return {
    kind: "fallback",
    title,
    message:
      'Unsupported figure type "' + (typeof data.type === "string" ? data.type : "unknown") + '"',
  };
}

export function barPercent(value: number, peak: number) {
  return value === 0 || peak === 0 ? 0 : Math.max(2, Math.round((Math.abs(value) / peak) * 100));
}

export function trendScale(values: number[]) {
  const lo = Math.min(...values),
    hi = Math.max(...values);
  // Halve both operands only when opposite extremes overflow the span.
  const divisor = Number.isFinite(hi - lo) ? 1 : 2;
  const start = lo / divisor,
    span = hi / divisor - start;
  const position = (v: number) => (span === 0 ? 0.5 : (v / divisor - start) / span);
  const sum = lo + hi;
  const middle = Number.isFinite(sum) ? sum / 2 : lo / 2 + hi / 2;
  const ticks = [...new Set([hi, middle, lo])];
  return {
    position,
    ticks: ticks.map((value) => ({ value, label: String(value) })),
  };
}
