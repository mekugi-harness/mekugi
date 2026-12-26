import assert from "node:assert/strict";
import test from "node:test";
import { parseFigure } from "./figure.ts";
import {
  extractLegacyCellSortValue,
  extractStatusCellSortValue,
  figureToJson,
  figureToMarkdown,
  isExpandableFigure,
  isInlineStatusFigure,
  nextSortState,
  sortTableRows,
} from "./figure-actions.ts";

test("nextSortState cycles asc -> desc -> null and resets on new column", () => {
  assert.deepEqual(nextSortState(null, 1), { column: 1, direction: "asc" });
  assert.deepEqual(nextSortState({ column: 1, direction: "asc" }, 1), {
    column: 1,
    direction: "desc",
  });
  assert.equal(nextSortState({ column: 1, direction: "desc" }, 1), null);
  assert.deepEqual(nextSortState({ column: 1, direction: "desc" }, 2), {
    column: 2,
    direction: "asc",
  });
});

test("sortTableRows sorts numbers, strings, nulls-last, and preserves ties stably", () => {
  const rows = [
    ["item-10", 20, "b"],
    ["item-2", null, "a"],
    ["item-1", 5, "a"],
    ["item-3", 20, "c"],
  ];

  // Original order preserved when sort is null
  assert.deepEqual(
    sortTableRows(rows, null, extractLegacyCellSortValue).map((r) => r[0]),
    ["item-10", "item-2", "item-1", "item-3"],
  );

  // Numeric ascending with nulls last and stable ties
  assert.deepEqual(
    sortTableRows(rows, { column: 1, direction: "asc" }, extractLegacyCellSortValue).map(
      (r) => r[0],
    ),
    ["item-1", "item-10", "item-3", "item-2"],
  );

  // Numeric descending still keeps nulls last and preserves tie order
  assert.deepEqual(
    sortTableRows(rows, { column: 1, direction: "desc" }, extractLegacyCellSortValue).map(
      (r) => r[0],
    ),
    ["item-10", "item-3", "item-1", "item-2"],
  );

  // Natural numeric string sorting
  assert.deepEqual(
    sortTableRows(rows, { column: 0, direction: "asc" }, extractLegacyCellSortValue).map(
      (r) => r[0],
    ),
    ["item-1", "item-2", "item-3", "item-10"],
  );
});

test("sortTableRows extracts rich status table cells accurately", () => {
  const rows = [
    [
      { kind: "badge", label: "beta" },
      { kind: "value", value: 120, unit: "ms", interpretation: "unfavorable" },
      { kind: "status", state: "failed" },
    ],
    [
      { kind: "badge", label: "alpha" },
      { kind: "value", value: 24, unit: "ms", interpretation: "favorable" },
      { kind: "status", state: "passed" },
    ],
  ];

  const byValue = sortTableRows(rows, { column: 1, direction: "asc" }, extractStatusCellSortValue);
  assert.equal(byValue[0][0].label, "alpha");
  assert.equal(byValue[1][0].label, "beta");

  const byBadgeDesc = sortTableRows(
    rows,
    { column: 0, direction: "desc" },
    extractStatusCellSortValue,
  );
  assert.equal(byBadgeDesc[0][0].label, "beta");
});

test("figureToMarkdown formats table, bar, status, steps, and metrics", () => {
  const table = parseFigure(
    JSON.stringify({
      type: "table",
      title: "Matrix",
      unit: "s",
      note: "Median of 3 runs.",
      columns: ["Target", "Build"],
      rows: [
        ["linux|x64", 42],
        ["macos", null],
      ],
    }),
  );
  const tableMd = figureToMarkdown(table);
  assert.ok(tableMd);
  assert.match(tableMd, /^### Matrix \(s\)/);
  assert.ok(tableMd.includes("| linux\\|x64 | 42 |"));
  assert.ok(tableMd.includes("| macos |  |"));
  assert.ok(tableMd.endsWith("Median of 3 runs."));

  const bar = parseFigure(
    JSON.stringify({
      type: "bar",
      title: "Latency",
      unit: "ms",
      items: [{ label: "p50", value: 12 }],
    }),
  );
  const barMd = figureToMarkdown(bar);
  assert.ok(barMd);
  assert.ok(barMd.includes("| Label | Value (ms) |"));
  assert.ok(barMd.includes("| p50 | 12 ms |"));

  const status = parseFigure(
    JSON.stringify({
      type: "status",
      title: "Checks",
      layout: "summary",
      aggregate: "failed",
      counts: {
        failed: 1,
        blocked: 0,
        running: 0,
        pending: 0,
        cancelled: 0,
        unknown: 0,
        skipped: 0,
        passed: 1,
        total: 2,
      },
      items: [
        { label: "lint", state: "passed" },
        { label: "e2e", state: "failed", detail: "timeout" },
      ],
    }),
  );
  const statusMd = figureToMarkdown(status);
  assert.ok(statusMd);
  assert.ok(statusMd.includes("1/2 passed"));
  assert.ok(statusMd.includes("- ✓ **lint** (passed)"));
  assert.ok(statusMd.includes("- ✗ **e2e** (failed): timeout"));

  const steps = parseFigure(
    JSON.stringify({
      type: "steps",
      title: "Deploy",
      items: [{ title: "Build", text: "Compile assets", code: "just webui" }],
    }),
  );
  const stepsMd = figureToMarkdown(steps);
  assert.ok(stepsMd);
  assert.ok(stepsMd.includes("1. **Build**"));
  assert.ok(stepsMd.includes("just webui"));

  const metrics = parseFigure(
    JSON.stringify({
      type: "metrics",
      title: "Vitals",
      items: [
        { label: "LCP", value: 1.4, display: "1.4 s", interpretation: "favorable", detail: "p75" },
      ],
    }),
  );
  const metricsMd = figureToMarkdown(metrics);
  assert.ok(metricsMd);
  assert.ok(metricsMd.includes("| Metric | Value | Detail |"));
  assert.ok(metricsMd.includes("| LCP | 1.4 s | p75 |"));
});

test("figureToMarkdown returns null for unsupported families", () => {
  const diagram = parseFigure(
    JSON.stringify({
      type: "diagram",
      title: "DAG",
      nodes: [{ id: "a", label: "A" }],
      edges: [],
    }),
  );
  assert.equal(figureToMarkdown(diagram), null);
  assert.equal(figureToMarkdown({ kind: "fallback", message: "bad" }), null);
});

test("isExpandableFigure and isInlineStatusFigure classify figures properly", () => {
  const table = parseFigure(
    JSON.stringify({ type: "table", title: "T", columns: ["A"], rows: [["1"]] }),
  );
  const diagram = parseFigure(
    JSON.stringify({ type: "diagram", title: "D", nodes: [{ id: "a", label: "A" }], edges: [] }),
  );
  const bar = parseFigure(
    JSON.stringify({ type: "bar", title: "B", items: [{ label: "x", value: 1 }] }),
  );
  const inlineStatus = parseFigure(
    JSON.stringify({
      type: "status",
      title: "Build",
      layout: "inline",
      aggregate: "passed",
      counts: {
        failed: 0,
        blocked: 0,
        running: 0,
        pending: 0,
        cancelled: 0,
        unknown: 0,
        skipped: 0,
        passed: 1,
        total: 1,
      },
      items: [{ label: "ok", state: "passed" }],
    }),
  );
  assert.equal(isExpandableFigure(table), true);
  assert.equal(isExpandableFigure(diagram), true);
  assert.equal(isExpandableFigure(bar), false);
  assert.equal(isExpandableFigure(inlineStatus), false);
  assert.equal(isInlineStatusFigure(inlineStatus), true);
  assert.equal(isInlineStatusFigure(table), false);
});

test("figureToJson pretty-prints raw payload or falls back to parsed figure", () => {
  const raw = '{"type":"bar","title":"B","items":[{"label":"x","value":1}]}';
  const parsed = parseFigure(raw);
  assert.equal(figureToJson(parsed, raw), JSON.stringify(JSON.parse(raw), null, 2));
  assert.equal(figureToJson(parsed), JSON.stringify(parsed, null, 2));
});
