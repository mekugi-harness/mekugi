type RecordData = Record<string, unknown>;
type Fact = "neutral" | "favorable" | "unfavorable";
export type Reading = {
  label: string;
  value: number;
  exact: string;
  display: string;
  fact: Fact;
  detail?: string;
  meter?: number;
  group?: string;
  series?: number;
};
type Ratings = {
  kind: "ratings";
  criteria: string[];
  max: number;
  items: { label: string; scores: (number | null)[] }[];
};
export type Model = { family: "measurements" } & (
  | Ratings
  | { kind: "metrics"; cards: boolean; items: Reading[] }
  | { kind: "bar"; items: Reading[]; peak: number; origin: number }
  | { kind: "invalid" }
);

function record(v: unknown): v is RecordData {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}
function label(v: unknown): v is string {
  return typeof v === "string" && !!v.trim() && [...v].length <= 100;
}
function list(v: unknown, max: number): v is unknown[] {
  return Array.isArray(v) && v.length > 0 && v.length <= max;
}
function number(v: unknown): v is number {
  return typeof v === "number" && Number.isFinite(v);
}
function reading(item: RecordData, unit: unknown): Reading | null {
  const { label: name, value, display, detail, interpretation: fact, meter } = item;
  if (
    !label(name) ||
    !number(value) ||
    (display !== undefined && !label(display)) ||
    (fact !== "neutral" && fact !== "favorable" && fact !== "unfavorable") ||
    (detail !== undefined && typeof detail !== "string") ||
    (unit !== undefined && typeof unit !== "string")
  )
    return null;
  const exact = unit ? value + " " + unit : String(value);
  const result: Reading = { label: name, value, display: display ?? exact, exact, fact, detail };
  if (meter !== undefined) {
    if (!record(meter)) return null;
    const { min = 0, max } = meter;
    if (!number(min) || !number(max) || min >= max || value < min || value > max) return null;
    const scale = Math.max(Math.abs(min), Math.abs(max));
    result.meter = 100 * ((value / scale - min / scale) / (max / scale - min / scale));
  }
  return result;
}

export function parse(data: RecordData): Model | null {
  const { type, criteria, max, items, labels, series, layout, unit } = data;
  if (type === "trend") return null;
  const family = "measurements";
  const invalid: Model = { family, kind: "invalid" };
  if (type === "ratings") {
    if (
      !list(criteria, 10) ||
      !criteria.every(label) ||
      !number(max) ||
      !Number.isInteger(max) ||
      max < 2 ||
      max > 10 ||
      !list(items, 24)
    )
      return invalid;
    const rows: Ratings["items"] = [];
    for (const item of items) {
      if (
        !record(item) ||
        !label(item.label) ||
        !Array.isArray(item.scores) ||
        item.scores.length !== criteria.length ||
        !item.scores.every(
          (s) => s === null || (number(s) && Number.isInteger(s) && s >= 0 && s <= max),
        )
      )
        return invalid;
      rows.push({ label: item.label, scores: item.scores });
    }
    return { family, kind: type, max, criteria, items: rows };
  }
  const rows: Reading[] = [];
  if (type === "bar" && items === undefined) {
    if (
      !list(labels, 32) ||
      !labels.every(label) ||
      !list(series, 6) ||
      series.length * labels.length > 128
    )
      return invalid;
    for (const [i, group] of labels.entries()) {
      for (const [j, s] of series.entries()) {
        if (!record(s)) return invalid;
        const { values, interpretations, display } = s;
        if (
          !Array.isArray(values) ||
          values.length !== labels.length ||
          !Array.isArray(interpretations) ||
          interpretations.length !== labels.length ||
          (display !== undefined && (!Array.isArray(display) || display.length !== labels.length))
        )
          return invalid;
        const row = reading(
          {
            label: s.name,
            value: values[i],
            interpretation: interpretations[i],
            display: display?.[i],
          },
          unit,
        );
        if (!row) return invalid;
        rows.push({ ...row, group: j === 0 ? group : undefined, series: j });
      }
    }
  } else {
    if (labels !== undefined || series !== undefined || !list(items, type === "metrics" ? 12 : 64))
      return invalid;
    if (
      type === "bar" &&
      items.every((i) => record(i) && Object.keys(i).every((k) => k === "value" || k === "label"))
    )
      return null;
    for (const item of items) {
      if (!record(item)) return invalid;
      const row = reading(item, item.unit ?? unit);
      if (!row) return invalid;
      rows.push(row);
    }
  }
  if (type === "metrics") {
    if (layout !== undefined && layout !== "cards" && layout !== "strip" && layout !== "auto")
      return invalid;
    const cards =
      layout === "cards" ||
      (layout !== "strip" && rows.some((r) => r.meter !== undefined || r.detail));
    return { family, kind: type, cards, items: rows };
  }
  return bars(rows);
}

export function bars(rows: Reading[]): Model {
  const values = rows.map((r) => r.value);
  const origin = Math.min(...values) < 0 ? (Math.max(...values) > 0 ? 50 : 100) : 0;
  return {
    family: "measurements",
    kind: "bar",
    origin,
    peak: Math.max(...values.map(Math.abs)),
    items: rows,
  };
}
