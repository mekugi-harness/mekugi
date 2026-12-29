import assert from "node:assert/strict";
import test from "node:test";
import { parseFigure, barPercent, trendScale } from "./figure.ts";

test("parseFigure handles valid bar and table payloads", () => {
  const bar = parseFigure(
    JSON.stringify({
      version: 1,
      type: "bar",
      title: "Build times",
      unit: "s",
      items: [
        { label: "Linux", value: 8 },
        { label: "macOS", value: 3 },
      ],
    }),
  );
  assert.equal(bar.kind, "bar");
  assert.equal(bar.unit, "s");
  assert.equal(bar.items.length, 2);

  const seriesBar = parseFigure(
    JSON.stringify({
      version: 1,
      type: "bar",
      title: "Sample",
      unit: "ms",
      labels: ["A", "B", "C"],
      series: [
        {
          name: "Latency",
          values: [12, 30, 7],
          interpretations: ["neutral", "neutral", "neutral"],
        },
      ],
    }),
  );
  assert.equal(seriesBar.kind, "family");
  assert.equal(seriesBar.model.family, "measurements");
  assert.equal(seriesBar.model.kind, "bar");
  assert.equal(seriesBar.model.items.length, 3);

  const table = parseFigure(
    JSON.stringify({
      type: "table",
      title: "OS Matrix",
      columns: ["OS", "Sec"],
      rows: [
        ["Linux", 8],
        ["macOS", 3],
      ],
    }),
  );
  assert.equal(table.kind, "table");
  assert.equal(table.rows.length, 2);
});

test("parseFigure handles valid trend and diagram payloads and rejects malformed ones", () => {
  const trend = parseFigure(
    JSON.stringify({
      version: 1,
      type: "trend",
      title: "Latency",
      unit: "ms",
      labels: ["Mon", "Tue", "Wed"],
      series: [
        { name: "p50", values: [12, 11, 9] },
        { name: "p95", values: [40, 36, 28] },
      ],
    }),
  );
  assert.equal(trend.kind, "trend");
  assert.equal(trend.series.length, 2);

  const badTrend = parseFigure(
    JSON.stringify({
      version: 1,
      type: "trend",
      title: "Bad",
      labels: ["a", "b"],
      series: [{ name: "s", values: [1] }],
    }),
  );
  assert.equal(badTrend.kind, "fallback");

  const diagram = parseFigure(
    JSON.stringify({
      version: 1,
      type: "diagram",
      title: "Release Flow",
      nodes: [
        { id: "build", label: "Build" },
        { id: "test", label: "Test" },
        { id: "ship", label: "Ship" },
      ],
      edges: [
        { from: "build", to: "test" },
        { from: "test", to: "ship" },
        { from: "build", to: "ship", label: "fast-path" },
      ],
    }),
  );
  assert.equal(diagram.kind, "diagram");
  assert.equal(diagram.edges.length, 3);

  const cyclic = parseFigure(
    JSON.stringify({
      version: 1,
      type: "diagram",
      title: "Cycle",
      nodes: [
        { id: "a", label: "A" },
        { id: "b", label: "B" },
      ],
      edges: [
        { from: "a", to: "b" },
        { from: "b", to: "a" },
      ],
    }),
  );
  assert.equal(cyclic.kind, "diagram");
  assert.equal(cyclic.edges.length, 2);

  const uiErr = parseFigure(
    JSON.stringify({
      version: 1,
      type: "ui_error",
      error: "unknown component <Bad>",
      source: "<Bad />",
    }),
  );
  assert.equal(uiErr.kind, "fallback");
  assert.equal(uiErr.title, "UI render error");
  assert.equal(uiErr.message, "unknown component <Bad>");
  assert.equal(uiErr.source, "<Bad />");

  const dangling = parseFigure(
    JSON.stringify({
      version: 1,
      type: "diagram",
      title: "Dangling",
      nodes: [{ id: "a", label: "A" }],
      edges: [{ from: "a", to: "missing" }],
    }),
  );
  assert.equal(dangling.kind, "fallback");
});

test("parseFigure falls back safely on future schema version and malformed JSON", () => {
  const future = parseFigure(
    JSON.stringify({ version: 3, type: "bar", title: "Future chart", items: [] }),
  );
  assert.equal(future.kind, "fallback");
  assert.equal(future.title, "Future chart");
  assert.match(future.message, /v3/);

  const bad = parseFigure("{not-json");
  assert.equal(bad.kind, "fallback");
});

test("parseFigure preserves distinct diagram node IDs differing by whitespace", () => {
  const diagram = parseFigure(
    JSON.stringify({
      version: 1,
      type: "diagram",
      title: "Whitespace IDs",
      nodes: [
        { id: "build", label: " Build " },
        { id: "build ", label: "Build Copy" },
      ],
      edges: [{ from: "build", to: "build ", label: " sync " }],
    }),
  );
  assert.equal(diagram.kind, "diagram");
  assert.equal(diagram.nodes[0].id, "build");
  assert.equal(diagram.nodes[0].label, "Build");
  assert.equal(diagram.nodes[1].id, "build ");
  assert.equal(diagram.edges[0].from, "build");
  assert.equal(diagram.edges[0].to, "build ");
  assert.equal(diagram.edges[0].label, "sync");

  const blankId = parseFigure(
    JSON.stringify({
      version: 1,
      type: "diagram",
      title: "Blank ID",
      nodes: [{ id: "   ", label: "Blank" }],
      edges: [],
    }),
  );
  assert.equal(blankId.kind, "fallback");
});

test("bar minima apply only to nonzero magnitudes", () => {
  for (const [values, expected] of [
    [
      [0, 100],
      [0, 100],
    ],
    [
      [0, 0],
      [0, 0],
    ],
    [
      [-100, -0.01, 0],
      [100, 2, 0],
    ],
  ]) {
    const peak = Math.max(...values.map(Math.abs));
    assert.deepEqual(
      values.map((v) => barPercent(v, peak)),
      expected,
    );
  }
});
test("trend positions use the full measured range", () => {
  for (const values of [
    [0.001, 0.002, 0.003],
    [-9, -6, -3],
    [-Number.MAX_VALUE, 0, Number.MAX_VALUE],
    [1e100, 2e100, 3e100],
  ]) {
    const scale = trendScale(values);
    values.forEach((v, i) => assert.ok(Math.abs(scale.position(v) - i / 2) < Number.EPSILON));
    assert.equal(new Set(scale.ticks.map((t) => t.label)).size, 3);
  }
  for (const values of [[1], [0, 0], [-4, -4]])
    assert.equal(trendScale(values).position(values[0]), 0.5);
});

test("close trend measurements label the plotted midpoint exactly", () => {
  assert.equal(trendScale([1e100, 3e100]).ticks[1].label, "2e+100");
  const { ticks } = trendScale([12.34, 12.37]);
  assert.deepEqual(
    ticks.map((tick) => tick.label),
    ["12.37", "12.355", "12.34"],
  );
  for (const { value, label } of ticks) {
    assert.equal(Number(label), value);
  }
});

test("v2 consumes frozen sources and rejects unsafe retained links", () => {
  const bar = {
    items: [
      { label: "Linux", value: 8 },
      { label: "macOS", value: 13 },
    ],
    sources: [
      { label: "Build logs", url: "https://example.org/ci/runs/42#build" },
      { label: "Runner specs", url: "https://example.org/runners" },
    ],
    title: "Build times",
    type: "bar",
    unit: "s",
    version: 1,
  };
  const parsed = parseFigure(JSON.stringify(bar));
  assert.equal(parsed.version, 1);
  assert.deepEqual(parsed.sources, bar.sources);
  for (const url of [
    "http://example.org/",
    "javascript:alert(1)",
    "https://user@example.org/",
    "https://example.org/\n",
    "/local",
  ]) {
    bar.sources[0].url = url;
    assert.equal(parseFigure(JSON.stringify(bar)).kind, "fallback");
  }
  for (const data of [
    {
      columns: ["Target"],
      rows: [[{ unexpected: true }]],
      title: "Test matrix",
      type: "table",
      version: 1,
    },

    { type: { toString: 0 } },
    { version: { toString: 0 } },
  ]) {
    assert.equal(parseFigure(JSON.stringify(data)).kind, "fallback");
  }
});

test("reports keep valid siblings and never descend into a second report", () => {
  const report = {
    version: 1,
    type: "report",
    title: "CI",
    blocks: [
      { type: "heading", text: "<b>Results</b>" },
      { type: "report", blocks: [] },
      { type: "text", version: null, text: "bad" },
      { type: "table", title: "Tests", columns: ["Passed"], rows: [[12]] },
      { type: "text", text: "**Done**" },
    ],
  };
  const parsed = parseFigure(JSON.stringify(report));
  assert.equal(parsed.kind, "family");
  const blocks = parsed.model.blocks;
  assert.equal(blocks[0].text, "<b>Results</b>");
  assert.equal(blocks[1].figure.kind, "fallback");
  assert.equal(blocks[2].figure.kind, "fallback");
  assert.equal(blocks[3].figure.version, 1);
  assert.equal(blocks[4].text, "**Done**");
  for (const children of [[], Array(9).fill(report.blocks[3]), Array(13).fill(report.blocks[0])]) {
    assert.equal(parseFigure(JSON.stringify({ ...report, blocks: children })).kind, "fallback");
  }
});
