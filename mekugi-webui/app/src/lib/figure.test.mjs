import assert from "node:assert/strict";
import test from "node:test";
import { parseFigure } from "./figure.ts";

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
  assert.equal(cyclic.kind, "fallback");
  assert.match(cyclic.message, /DAG/);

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
    JSON.stringify({ version: 2, type: "bar", title: "Future chart", items: [] }),
  );
  assert.equal(future.kind, "fallback");
  assert.equal(future.title, "Future chart");
  assert.match(future.message, /v2/);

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
