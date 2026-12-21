import assert from "node:assert/strict";
import test from "node:test";
import { parseFigure } from "../../figure.ts";
const parse = (data) => parseFigure(JSON.stringify({ version: 1, title: "CI", ...data }));
test("retained checks cannot turn a cancelled run into success", () => {
  const data = {
    type: "status",
    items: [{ label: "Test", state: "cancelled" }],
    aggregate: "cancelled",
    counts: {
      total: 1,
      passed: 0,
      failed: 0,
      running: 0,
      pending: 0,
      blocked: 0,
      cancelled: 1,
      unknown: 0,
      skipped: 0,
    },
  };
  assert.equal(parse(data).model.layout, "inline");
  for (const bad of [
    { aggregate: "passed" },
    { counts: { ...data.counts, passed: 1 } },
    { items: [] },
    { links: [{ label: "Logs", url: "javascript:alert()" }] },
  ]) {
    assert.equal(parse({ ...data, ...bad }).kind, "fallback");
  }
});
const table = (cell) => parse({ type: "table", columns: ["Job", "Time"], rows: [["Test", cell]] });
test("typed tables preserve frozen interpretations and reject unsafe links", () => {
  const value = { kind: "value", value: -9, interpretation: "favorable" };
  assert.deepEqual(table(value).model.rows[0][1], value);
  for (const bad of [
    { kind: "link", label: "Job", url: "http://example.org/" },
    { kind: "value", value: 1 },
    { kind: "status", state: "ok" },
  ])
    assert.equal(table(bad).kind, "fallback");
});
