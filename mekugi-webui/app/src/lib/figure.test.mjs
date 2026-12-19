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
