import { renderModules } from "../../test/render.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";

const { load, render } = await renderModules();

globalThis.location ??= new URL("http://localhost/");
globalThis.addEventListener ??= () => {};
const { default: Transcript } = await load("$lib/Transcript.svelte");
const { mergeEdits } = await load("$lib/kinds.ts");

// One settled fileChange item for one file, as the stream projects it.
const edit = (seq, verb, path, label, extra = {}) => ({
  seq,
  position: seq,
  agent: "/root",
  kind: "tool",
  values: [{ kind: "op", verb, path, label, code: `@@ ${seq} @@`, lang: "diff", foldSource: true }],
  ...extra,
});

test("consecutive settled edits to one file share a row", () => {
  const entries = [
    edit(1, "Create", "new.go", "+9 −0"),
    edit(2, "Edit", "new.go", "+2 −1"),
    edit(3, "Edit", "fs_call.rs", "+1 −0"),
    edit(4, "Edit", "fs_call.rs", "+3 −1"),
    edit(5, "Edit", "mod.rs", "+1 −0"),
    edit(6, "Edit", "fs_call.rs", "+7 −0"),
    edit(7, "Edit", "fs_call.rs", undefined, { outcome: "error" }),
  ];
  entries[6].values[0].failed = true;
  const html = render(Transcript, { props: { entries } }).body;
  const rows = [...html.matchAll(/data-entry="(\d+)"/g)].map((match) => Number(match[1]));
  assert.deepEqual(rows, [1, 3, 5, 6, 7]);
  const row = (seq) => html.slice(html.indexOf(`data-entry="${seq}"`)).split("data-entry=")[1];
  assert.match(row(1), /Create/);
  assert.match(row(1), /11<\/span>/);
  assert.match(row(1), /×2/);
  assert.match(row(3), /4<\/span>/);
  assert.match(row(3), /×2/);
  assert.doesNotMatch(row(5), /×/);
  assert.doesNotMatch(row(6), /×/);
});

test("consecutive settled edits sum existing ×N counts from multi-edit cells", () => {
  const entries = [
    edit(1, "Edit", "config.go", "+32 −15 · ×2"),
    edit(2, "Edit", "config.go", "+4 −1"),
    edit(3, "Edit", "config.go", "+1 −0 · ×3"),
  ];
  const html = render(Transcript, { props: { entries } }).body;
  const rows = [...html.matchAll(/data-entry="(\d+)"/g)].map((match) => Number(match[1]));
  assert.deepEqual(rows, [1]);
  assert.match(html, /37<\/span>/);
  assert.match(html, /16<\/span>/);
  assert.match(html, /×6/);
});

test("consecutive retained code-mode file edits coalesce after receipt hydration", () => {
  const receipts = new Map([
    ["fc-1", [{ kind: "op", verb: "Edit", path: "NowView.svelte", label: "+1 −1" }]],
    ["fc-2", [{ kind: "op", verb: "Edit", path: "NowView.svelte", label: "+2 −2" }]],
    ["fc-3", [{ kind: "op", verb: "Edit", path: "NowView.svelte", label: "+1 −1" }]],
    ["fc-4", [{ kind: "op", verb: "Edit", path: "WorkDetailView.svelte", label: "+1 −1" }]],
    ["fc-5", [{ kind: "op", verb: "Edit", path: "WorkDetailView.svelte", label: "+1 −1" }]],
  ]);
  const retained = (seq, itemId) => ({
    seq,
    position: seq,
    turnId: "turn-1",
    itemId,
    content: { turnId: "turn-1", itemId },
    agent: "/root",
    kind: "tool",
    retainedFileChange: true,
    values: [],
  });
  const entries = [
    retained(1, "fc-1"),
    retained(2, "fc-2"),
    retained(3, "fc-missing"),
    retained(4, "fc-3"),
    retained(5, "fc-4"),
    retained(6, "fc-5"),
  ];
  const hydrate = (entry) => {
    const values = receipts.get(entry.itemId);
    return values ? { ...entry, values } : entry;
  };
  const transcript = {
    entry: (seq) => {
      const found = entries.find((entry) => entry.seq === seq);
      return found ? hydrate(found) : undefined;
    },
  };
  const html = render(Transcript, { props: { entries, transcript } }).body;
  const rows = [...html.matchAll(/data-entry="(\d+)"/g)].map((match) => Number(match[1]));
  assert.deepEqual(rows, [1, 5]);
  const row = (seq) => html.slice(html.indexOf(`data-entry="${seq}"`)).split("data-entry=")[1];
  assert.match(row(1), /NowView\.svelte/);
  assert.match(row(1), /4<\/span>/);
  assert.match(row(1), /×3/);
  assert.match(row(5), /WorkDetailView\.svelte/);
  assert.match(row(5), /2<\/span>/);
  assert.match(row(5), /×2/);

  const merged = mergeEdits([entries[0], entries[1], entries[3]].map(hydrate));
  assert.deepEqual(merged.editItemIds, ["fc-1", "fc-2", "fc-3"]);
});
