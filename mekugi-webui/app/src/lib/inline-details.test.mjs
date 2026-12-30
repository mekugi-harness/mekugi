import assert from "node:assert/strict";
import { test } from "node:test";
import { renderModules } from "../../test/render.mjs";

const { load, render } = await renderModules();
globalThis.location ??= new URL("http://localhost/");
globalThis.addEventListener ??= () => {};

const {
  INLINE_DETAIL_MAX_LINES,
  fitsInlineDetails,
  isShortDetailText,
  mustOpenDetailsPane,
  runExcerpt,
} = await load("$lib/inline-details.ts");
const { default: Transcript } = await load("$lib/Transcript.svelte");
const { itemToEntry } = await load("$lib/stream.svelte.ts");

test("isShortDetailText enforces line and character limits", () => {
  assert.equal(isShortDetailText(""), true);
  assert.equal(isShortDetailText("line 1\nline 2\n"), true);
  assert.equal(
    isShortDetailText(
      Array.from({ length: INLINE_DETAIL_MAX_LINES }, (_, i) => `l${i}`).join("\n"),
    ),
    true,
  );
  assert.equal(
    isShortDetailText(
      Array.from({ length: INLINE_DETAIL_MAX_LINES + 1 }, (_, i) => `l${i}`).join("\n"),
    ),
    false,
  );
  assert.equal(isShortDetailText("x".repeat(1601)), false);
});

test("automatic run quotes share the command budget and never widen a citation", () => {
  const item = {
    type: "commandExecution",
    status: "failed",
    command: "test",
    aggregatedOutput: "ok\n".repeat(19),
  };
  const reviewed = { runPreview: true, item };
  assert.equal(runExcerpt({ item }), undefined);
  assert.equal(runExcerpt({ item, runPreview: false }), undefined);
  assert.equal(runExcerpt(reviewed), item.aggregatedOutput);
  item.aggregatedOutput += "error\n";
  assert.equal(runExcerpt(reviewed), undefined);
  assert.equal(runExcerpt(reviewed, { first: 20, last: 20 }), "error");
  assert.equal(runExcerpt(reviewed, { first: 20, last: 21 }), undefined);
  item.aggregatedOutput = "x".repeat(1597);
  assert.equal(runExcerpt(reviewed), undefined);
  item.aggregatedOutput = "one\npartial\n... 200 bytes omitted ...\nlast";
  assert.equal(runExcerpt(reviewed, { first: 2, last: 2 }), undefined);
  item.aggregatedOutput = "one\npartial\n... command output truncated for persistence ...\nlast";
  assert.equal(runExcerpt(reviewed, { first: 1, last: 1 }), "one");
  assert.equal(runExcerpt(reviewed, { first: 2, last: 2 }), undefined);
  assert.equal(runExcerpt(reviewed, { first: 4, last: 4 }), undefined);
  for (const status of ["inProgress", "declined"]) {
    assert.equal(runExcerpt({ ...reviewed, item: { ...item, status } }), undefined);
  }
  assert.equal(
    runExcerpt({ ...reviewed, item: { type: "agentMessage", text: "other" } }),
    undefined,
  );
});

test("mustOpenDetailsPane routes long or non-inline entries directly to the pane", () => {
  assert.equal(mustOpenDetailsPane({ seq: 1, kind: "user", turn: 1 }), true);
  assert.equal(mustOpenDetailsPane({ seq: 1, kind: "tool", retainedFileChange: true }), true);
  assert.equal(
    mustOpenDetailsPane({
      seq: 1,
      kind: "tool",
      values: [{ kind: "op", verb: "Run", tail: ["a", "b"], tailOmitted: 25 }],
    }),
    true,
  );
  assert.equal(
    mustOpenDetailsPane({
      seq: 1,
      kind: "tool",
      values: [{ kind: "op", verb: "Run", tail: ["ok"], tailOmitted: 0 }],
    }),
    false,
  );
});

test("fitsInlineDetails expands concise command, MCP, and compaction items inline", () => {
  const toolEntry = { seq: 1, kind: "tool" };
  assert.equal(
    fitsInlineDetails(toolEntry, {
      id: "cmd-1",
      type: "commandExecution",
      command: "git status -sb",
      cwd: "/repo",
      status: "completed",
      aggregatedOutput: "## main\n M src/App.svelte\n",
    }),
    true,
  );
  assert.equal(
    fitsInlineDetails(toolEntry, {
      id: "cmd-2",
      type: "commandExecution",
      command: "cat big.log",
      cwd: "/repo",
      status: "completed",
      aggregatedOutput: Array.from({ length: 30 }, (_, i) => `row ${i}`).join("\n"),
    }),
    false,
  );
  assert.equal(
    fitsInlineDetails(toolEntry, {
      id: "fc-1",
      type: "fileChange",
      changes: [],
      status: "completed",
    }),
    false,
  );
  assert.equal(
    fitsInlineDetails(
      { seq: 2, kind: "compaction" },
      {
        id: "cmp-1",
        type: "contextCompaction",
        summary: "Compacted 3 turns.",
      },
    ),
    true,
  );
});

test("reasoning entries never render Details-pane inspect controls", () => {
  const singleLine = itemToEntry(
    { id: "r1", type: "reasoning", summary: ["Checking layout"], content: [] },
    1,
    1,
    "turn-1",
  );
  const multiLine = itemToEntry(
    {
      id: "r2",
      type: "reasoning",
      summary: ["**Checking layout**\n\nMore detail here."],
      content: [],
    },
    2,
    1,
    "turn-1",
  );
  assert.equal(singleLine?.content, undefined);
  assert.equal(multiLine?.content, undefined);
  const html = render(Transcript, {
    props: { entries: [singleLine, multiLine], onselect() {} },
  }).body;
  assert.doesNotMatch(html, /class="inspect/);
  assert.doesNotMatch(html, /aria-label="Details"/);
});
