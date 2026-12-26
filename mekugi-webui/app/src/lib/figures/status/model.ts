import { parseSources, type Source } from "../shared/model";

export const glyphs = {
  failed: "✗",
  blocked: "⊘",
  running: "◐",
  pending: "○",
  cancelled: "×",
  unknown: "?",
  skipped: "↷",
  passed: "✓",
};
export type State = keyof typeof glyphs;
export type Item = { label: string; state: State; detail?: string };
export type Cell =
  | string
  | number
  | boolean
  | null
  | { kind: "status"; state: State; label?: string }
  | ({ kind: "link" } & Source)
  | { kind: "badge"; label: string }
  | {
      kind: "value";
      value: number;
      unit?: string;
      display?: string;
      interpretation: "favorable" | "unfavorable" | "neutral";
    };
type Checks = {
  type: "status";
  layout: "inline" | "summary" | "list";
  items: Item[];
  aggregate: State;
  counts: Record<State | "total", number>;
  links: Source[];
  meta: string[];
};
export type Model = { family: "status" } & (
  | Checks
  | { type: "table"; title: string; columns: string[]; rows: Cell[][] }
);

function label(s: unknown): s is string {
  return typeof s === "string" && !!s.trim() && [...s].length <= 100;
}
function state(s: unknown): s is State {
  return typeof s === "string" && Object.hasOwn(glyphs, s);
}
function record(v: unknown): v is Record<string, unknown> {
  return !!v && typeof v === "object" && !Array.isArray(v);
}
function item(v: unknown): v is Item {
  return (
    record(v) &&
    label(v.label) &&
    state(v.state) &&
    (v.detail === undefined || typeof v.detail === "string")
  );
}
function cell(v: unknown): v is Cell {
  if (!record(v))
    return (
      v === null ||
      typeof v === "boolean" ||
      Number.isFinite(v) ||
      (typeof v === "string" && [...v].length <= 512)
    );
  switch (v.kind) {
    case "status":
      return state(v.state) && (v.label === undefined || label(v.label));
    case "link":
      return !!parseSources([v]);
    case "badge":
      return label(v.label);
    case "value":
      return (
        Number.isFinite(v.value) &&
        (v.unit === undefined || typeof v.unit === "string") &&
        (v.display === undefined || typeof v.display === "string") &&
        (v.interpretation === "neutral" ||
          v.interpretation === "favorable" ||
          v.interpretation === "unfavorable")
      );
    default:
      return false;
  }
}

export function parse(data: Record<string, unknown>): Model | null {
  if (data.type === "table") {
    const { columns, rows, title } = data;
    if (
      typeof title !== "string" ||
      !Array.isArray(columns) ||
      !columns.length ||
      columns.length > 16 ||
      !columns.every(label) ||
      !Array.isArray(rows) ||
      !rows.length ||
      rows.length > 256 ||
      !rows.every((row) => Array.isArray(row) && row.length === columns.length && row.every(cell))
    )
      return null;
    return { family: "status", type: "table", title, columns, rows };
  }
  const { items, aggregate, counts, meta = [], layout = "auto" } = data;
  const links = parseSources(data.links);
  if (
    data.type !== "status" ||
    !Array.isArray(items) ||
    !items.length ||
    items.length > 64 ||
    !items.every(item) ||
    !Array.isArray(meta) ||
    meta.length > 6 ||
    !meta.every(label) ||
    !links ||
    links.length > 4 ||
    !state(aggregate) ||
    !record(counts) ||
    counts.total !== items.length
  )
    return null;
  const resolved = layout === "auto" ? (items.length === 1 ? "inline" : "summary") : layout;
  if (
    (resolved !== "list" && resolved !== "summary" && resolved !== "inline") ||
    (resolved === "inline" && items.length !== 1)
  )
    return null;
  const states = Object.keys(glyphs) as State[];
  if (
    states.some((key) => counts[key] !== items.filter((i) => i.state === key).length) ||
    states.find((key) => counts[key]) !== aggregate
  )
    return null;
  return {
    family: "status",
    type: "status",
    layout: resolved,
    items,
    aggregate,
    counts: counts as Checks["counts"],
    links,
    meta,
  };
}
