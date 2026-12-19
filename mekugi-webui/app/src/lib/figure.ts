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

export type FallbackFigure = {
  kind: "fallback";
  title?: string;
  message: string;
};

export type ParsedFigure = BarFigure | TableFigure | FallbackFigure;

const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

const cleanText = (v: unknown): string | undefined =>
  typeof v === "string" && v.trim().length > 0 ? v.trim() : undefined;

const isCell = (v: unknown): v is FigureCell =>
  v === null ||
  typeof v === "string" ||
  typeof v === "boolean" ||
  (typeof v === "number" && Number.isFinite(v));

export function parseFigure(raw: string): ParsedFigure {
  let data: unknown;
  try {
    data = JSON.parse(raw);
  } catch {
    return { kind: "fallback", message: "Figure unavailable (invalid payload)" };
  }
  if (!isRecord(data)) {
    return { kind: "fallback", message: "Figure unavailable (invalid payload)" };
  }
  const title = cleanText(data.title);
  const unit = cleanText(data.unit);
  const note = cleanText(data.note);
  const version = data.version === undefined ? 1 : data.version;
  if (version !== 1) {
    return {
      kind: "fallback",
      title,
      message: `Unsupported figure schema v${String(version)}`,
    };
  }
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
  return {
    kind: "fallback",
    title,
    message: `Unsupported figure type "${String(data.type ?? "unknown")}"`,
  };
}
