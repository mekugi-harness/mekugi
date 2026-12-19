import { test } from "bun:test";
import assert from "node:assert/strict";
import { parseFigure } from "../../figure";

function figure(items, layout) {
  return parseFigure(JSON.stringify({ version: 2, type: "cards", title: "Tools", layout, items }));
}

test("cards resolve automatic layout and preserve explicit comparisons", () => {
  const card = { title: "Recorder", headline: "Free" };
  assert.equal(figure([card]).model.layout, "profile");
  assert.equal(figure([card, card], "auto").model.layout, "compare");
  const four = Array.from({ length: 4 }, () => ({ ...card }));
  assert.equal(figure(four).model.layout, "list");
  assert.equal(figure(four, "compare").model.items.length, 4);
});

test("unsafe retained cards never reach the renderer", () => {
  for (const data of [
    "https://example.org/image",
    "data:image/svg+xml;base64,PHN2Zz4=",
    "data:image/png;base64,AA_=",
  ]) {
    assert.equal(figure([{ title: "A", thumbnail: { alt: "A", data } }]).kind, "fallback");
  }
  for (const url of ["http://example.org/", "javascript:alert(1)", "https://user@example.org/"]) {
    assert.equal(figure([{ title: "A", links: [{ label: "Open", url }] }]).kind, "fallback");
  }
});
