import type { FigureCell, ParsedFigure } from "./figure";
import { glyphs, type Cell as StatusCell } from "./figures/status/model";

export type SortDirection = "asc" | "desc";
export type TableSort = { column: number; direction: SortDirection } | null;

export function nextSortState(current: TableSort, column: number): TableSort {
  if (!current || current.column !== column) return { column, direction: "asc" };
  if (current.direction === "asc") return { column, direction: "desc" };
  return null;
}

export function extractLegacyCellSortValue(cell: FigureCell): string | number | null {
  if (cell === null) return null;
  if (typeof cell === "number") return Number.isFinite(cell) ? cell : null;
  if (typeof cell === "boolean") return cell ? "true" : "false";
  const trimmed = cell.trim();
  return trimmed === "" ? null : trimmed;
}

export function extractStatusCellSortValue(cell: StatusCell): string | number | null {
  if (cell === null) return null;
  if (typeof cell === "number") return Number.isFinite(cell) ? cell : null;
  if (typeof cell === "boolean") return cell ? "true" : "false";
  if (typeof cell === "string") {
    const trimmed = cell.trim();
    return trimmed === "" ? null : trimmed;
  }
  switch (cell.kind) {
    case "value":
      return Number.isFinite(cell.value) ? cell.value : null;
    case "status":
      return cell.label ? `${cell.state} ${cell.label}` : cell.state;
    case "link":
    case "badge":
      return cell.label;
  }
}

export function sortTableRows<T>(
  rows: readonly T[][],
  sort: TableSort,
  extract: (cell: T) => string | number | null,
): T[][] {
  if (!sort) return rows.map((row) => [...row]);
  const { column, direction } = sort;
  const factor = direction === "asc" ? 1 : -1;
  const decorated = rows.map((row, index) => ({ row, index, key: extract(row[column]) }));
  decorated.sort((a, b) => {
    if (a.key === null && b.key === null) return a.index - b.index;
    if (a.key === null) return 1;
    if (b.key === null) return -1;
    let cmp: number;
    if (typeof a.key === "number" && typeof b.key === "number") {
      cmp = a.key - b.key;
    } else {
      cmp = String(a.key).localeCompare(String(b.key), undefined, {
        numeric: true,
        sensitivity: "base",
      });
    }
    return cmp !== 0 ? cmp * factor : a.index - b.index;
  });
  return decorated.map((entry) => [...entry.row]);
}

export function isExpandableFigure(figure: ParsedFigure): boolean {
  if (figure.kind === "table" || figure.kind === "diagram") return true;
  if (figure.kind !== "family") return false;
  const { model } = figure;
  if (model.family === "diagram" || model.family === "timeline") return true;
  if (model.family === "status" && model.type === "table") return true;
  return false;
}

export function isInlineStatusFigure(figure: ParsedFigure): boolean {
  return (
    figure.kind === "family" &&
    figure.model.family === "status" &&
    figure.model.type === "status" &&
    figure.model.layout === "inline"
  );
}

export function figureToJson(figure: ParsedFigure, raw?: string): string {
  if (raw && raw.trim()) {
    try {
      return JSON.stringify(JSON.parse(raw), null, 2);
    } catch {
      // Fall through to parsed figure serialization.
    }
  }
  return JSON.stringify(figure, null, 2);
}

function escapeMdCell(value: string): string {
  return value.replaceAll("|", "\\|").replace(/\r?\n/g, " ");
}

function formatMdTable(columns: readonly string[], rows: readonly string[][]): string {
  const header = "| " + columns.map(escapeMdCell).join(" | ") + " |";
  const divider = "| " + columns.map(() => "---").join(" | ") + " |";
  const body = rows.map((row) => "| " + row.map(escapeMdCell).join(" | ") + " |");
  return [header, divider, ...body].join("\n");
}

function formatStatusCellMarkdown(cell: StatusCell): string {
  if (cell === null) return "";
  if (typeof cell !== "object") return String(cell);
  switch (cell.kind) {
    case "status":
      return cell.label
        ? `${glyphs[cell.state]} ${cell.state} ${cell.label}`
        : `${glyphs[cell.state]} ${cell.state}`;
    case "link":
      return `[${cell.label}](${cell.url})`;
    case "badge":
      return "`" + cell.label + "`";
    case "value":
      return (
        cell.display?.trim() ||
        [cell.value, cell.unit].filter((part) => part !== undefined && part !== "").join(" ")
      );
  }
}

function formatTitleHeading(title: string, unit?: string): string {
  return unit ? `### ${title} (${unit})` : `### ${title}`;
}

function withNote(body: string, note?: string): string {
  return note ? `${body}\n\n${note}` : body;
}

export function figureToMarkdown(
  figure: ParsedFigure,
  sortedRows?: readonly (FigureCell | StatusCell)[][],
): string | null {
  if (figure.kind === "fallback") return null;

  if (figure.kind === "table") {
    const rows = (sortedRows as readonly FigureCell[][] | undefined) ?? figure.rows;
    const body = formatMdTable(
      figure.columns,
      rows.map((row) => row.map((cell) => (cell === null ? "" : String(cell)))),
    );
    return withNote(`${formatTitleHeading(figure.title, figure.unit)}\n\n${body}`, figure.note);
  }

  if (figure.kind === "bar") {
    const valueCol = figure.unit ? `Value (${figure.unit})` : "Value";
    const body = formatMdTable(
      ["Label", valueCol],
      figure.items.map((item) => [
        item.label,
        figure.unit ? `${item.value} ${figure.unit}` : String(item.value),
      ]),
    );
    return withNote(`${formatTitleHeading(figure.title, figure.unit)}\n\n${body}`, figure.note);
  }

  if (figure.kind !== "family") return null;

  const { model } = figure;
  if (model.family === "status" && model.type === "table") {
    const rows = (sortedRows as readonly StatusCell[][] | undefined) ?? model.rows;
    const body = formatMdTable(
      model.columns,
      rows.map((row) => row.map(formatStatusCellMarkdown)),
    );
    return withNote(`${formatTitleHeading(figure.title, figure.unit)}\n\n${body}`, figure.note);
  }

  if (model.family === "status" && model.type === "status") {
    const lines: string[] = [formatTitleHeading(figure.title, figure.unit)];
    if (model.meta.length > 0 || model.layout === "summary") {
      const metaParts = [...model.meta];
      if (model.layout === "summary") {
        metaParts.push(`${model.counts.passed}/${model.counts.total} passed`);
      }
      lines.push("", metaParts.join(" · "));
    }
    lines.push(
      "",
      ...model.items.map((item) => {
        const base = `- ${glyphs[item.state]} **${item.label}** (${item.state})`;
        return item.detail ? `${base}: ${item.detail}` : base;
      }),
    );
    return withNote(lines.join("\n"), figure.note);
  }

  if (model.family === "steps") {
    const fence = "```";
    const lines: string[] = [formatTitleHeading(figure.title, figure.unit), ""];
    model.items.forEach((step, idx) => {
      lines.push(`${idx + 1}. **${step.title}**`);
      if (step.text) lines.push(`   ${step.text}`);
      if (step.code) {
        lines.push("   " + fence);
        for (const codeLine of step.code.split(/\r?\n/)) {
          lines.push(`   ${codeLine}`);
        }
        lines.push("   " + fence);
      }
      if (step.diagnostic) lines.push(`   Diagnostic: ${step.diagnostic}`);
    });
    return withNote(lines.join("\n"), figure.note);
  }

  if (model.family === "measurements" && (model.kind === "bar" || model.kind === "metrics")) {
    const hasDetail = model.items.some((item) => Boolean(item.detail));
    const hasGroup = model.items.some((item) => Boolean(item.group));
    const columns = [
      ...(hasGroup ? ["Group"] : []),
      model.kind === "metrics" ? "Metric" : "Label",
      "Value",
      ...(hasDetail ? ["Detail"] : []),
    ];
    const rows = model.items.map((item) => [
      ...(hasGroup ? [item.group ?? ""] : []),
      item.label,
      item.display,
      ...(hasDetail ? [item.detail ?? ""] : []),
    ]);
    const body = formatMdTable(columns, rows);
    return withNote(`${formatTitleHeading(figure.title, figure.unit)}\n\n${body}`, figure.note);
  }

  return null;
}
