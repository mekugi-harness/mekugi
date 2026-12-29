import assert from "node:assert/strict";
import { test } from "node:test";
import { parseFigure } from "../../figure.ts";
import { assistantBlocks, block, createAssistantBlocksParser } from "../../markdown.ts";
import schedule from "../../../../../../testdata/intelligent-ui-cards.json" with { type: "json" };
import panels from "../../../../../../testdata/intelligent-ui-panels.json" with { type: "json" };
import series from "../../../../../../testdata/intelligent-ui-series.json" with { type: "json" };
import specimen from "../../../../../../testdata/intelligent-ui.json" with { type: "json" };

const view = specimen.view;
const parse = (patch) => parseFigure(JSON.stringify({ ...view, ...patch }));
const ref = (key) => ({ ref: key });
const op = (name, ...args) => ({ op: name, args });
const show = (value) => ({ kind: "Value", props: { value } });
const fence = "\x60\x60\x60";
const raw = JSON.stringify(view);
const inline = [fence + "mekugi-view", raw, fence].join("\n");

test("native view stays between paragraphs and shares the response's Markdown references", () => {
  const before = "[See details][result]";
  const after = "[result]: https://example.org/";
  const first = assistantBlocks([before, inline].join("\n\n"));
  const complete = assistantBlocks([before, inline, after].join("\r\n\r\n"));
  assert.deepEqual(first.parts, [{ text: before + "\n" }, { view: raw }]);
  assert.equal(complete.parts[1].view, first.parts[1].view);
  assert.equal(complete.parts[2].text.trim(), after);
  assert.match(block(before, complete.context), /href="https:\/\/example.org\/"/);
  for (const example of [
    inline.slice(0, -2),
    inline.replace("mekugi-view", "mekugi-ui"),
    [fence + "\x60jsx", inline, fence + "\x60"].join("\n"),
    inline
      .split("\n")
      .map((s) => "> " + s)
      .join("\n"),
    inline
      .split("\n")
      .map((s) => "    " + s)
      .join("\n"),
  ])
    assert.equal(assistantBlocks(example), undefined);
});

test("mapped grouped bars interpret each series without losing the outer row", () => {
  const { initial } = parseFigure(JSON.stringify(series.view)).model;
  const [heading, chart] = initial.nodes[0].children;
  assert.equal(heading.text, "Results");
  assert.equal(chart.figure.title, "Build");
  assert.deepEqual(
    chart.figure.model.items.map((item) => item.fact),
    ["unfavorable", "favorable"],
  );
});

test("shared native specimen updates all dependent leaves and preserves the original frame", () => {
  const { initial } = parseFigure(raw).model;
  assert.equal(initial.nodes[1].text, "2 at or above threshold");
  assert.deepEqual(
    initial.nodes[2].figure.model.items.map((r) => r.value),
    [30, 12.5],
  );
  const changed = initial.change("min", 20);
  assert.equal(changed.nodes[1].text, "1 at or above threshold");
  assert.deepEqual(
    changed.nodes[2].figure.model.items.map((r) => r.label),
    ["Build"],
  );
  assert.deepEqual(initial.nodes[3].figure.columns, ["name", "before", "after", "change"]);
  assert.deepEqual(changed.nodes[3].figure.rows, [["Build", 10, 13, 30]]);
  assert.equal(changed.change("min", 50).nodes[3].kind, "Empty");
  assert.equal(changed.change("slow", 0), null);
  assert.equal(changed.change("min", 55), null);
  assert.equal(changed.change("min", {}), null);
  assert.equal(changed.nodes[0].value, 20);
  assert.equal(initial.nodes[3].figure.rows.length, 2);
});

test("labeled controls switch panels by value and retain edits across revisions", () => {
  const { initial, resume } = parseFigure(JSON.stringify(panels.view)).model;
  const [tabs, totals] = initial.nodes[0].children;
  assert.deepEqual(tabs.labels, ["Daily totals", "Method"]);
  assert.equal(tabs.value, "data");
  assert.equal(initial.change(tabs.target, "Method"), null);
  const [filter, chart] = totals.children;
  assert.deepEqual(filter.labels, ["All days", "20 mm or more"]);
  assert.equal(chart.figure.model.items.length, 3);
  const filtered = initial.change(filter.target, filter.options[1]);
  const [, bars, reset] = filtered.nodes[0].children[1].children;
  assert.deepEqual(
    bars.figure.model.items.map((r) => r.label),
    ["Tue"],
  );
  const notes = filtered.change(tabs.target, tabs.options[1]);
  const card = notes.nodes[0].children[1];
  assert.equal(card.title, "Measuring rainfall");
  assert.notEqual(card.key, totals.key);
  const back = card.children[1];
  assert.deepEqual(notes.change(back.target, back.next).nodes, filtered.nodes);
  assert.deepEqual(
    resume(
      new Map([
        ["min", 20],
        ["tab", "notes"],
      ]),
    ).nodes,
    notes.nodes,
  );
  assert.deepEqual(filtered.change(reset.target, reset.next).nodes, initial.nodes);
});

test("conditional rows share scope, skip inactive calculations and keep stable identities", () => {
  const rows = {
    kind: "Repeat",
    props: { as: "n", data: [0, 1, 2] },
    children: [
      {
        kind: "If",
        props: { test: op(">=", ref("n"), ref("min")) },
        children: [show(op("/", 10, ref("n")))],
      },
    ],
  };
  const { initial } = parse({ state: { min: 1 }, bindings: [], nodes: [rows, show("end")] }).model;
  assert.deepEqual(
    initial.nodes.map((n) => n.text),
    ["10", "5", "end"],
  );
  assert.deepEqual(initial.change("min", 2).nodes, initial.nodes.slice(1));
  assert.equal(initial.change("min", 0), null);
  assert.equal(initial.nodes[0].text, "10");
});

test("reject malformed branches and mismatched labels without breaking scalar options", () => {
  const branch = { kind: "If", children: [show(1)] };
  assert.equal(parse({ nodes: [branch] }).kind, "fallback");
  for (const children of [[], [show(1), show(2), show(3)]]) {
    assert.equal(
      parse({ nodes: [{ ...branch, props: { test: true }, children }] }).kind,
      "fallback",
    );
  }
  const props = { value: ref("min"), onChange: "min", options: [10, 20] };
  const withLabels = (labels) => parse({ nodes: [{ kind: "Tabs", props: { ...props, labels } }] });
  assert.deepEqual(withLabels([null, "Twenty"]).model.initial.nodes[0].labels, ["10", "Twenty"]);
  for (const labels of [false, [], ["Ten", 20], ["Ten", "  "]]) {
    assert.equal(withLabels(labels).kind, "fallback");
  }
});

test("each mapped button updates the matching intervals, milestone and target check", () => {
  const { initial, resume } = parseFigure(JSON.stringify(schedule.view)).model;
  const profiles = initial.nodes[0].children;
  assert.deepEqual(
    profiles.map((card) => card.title),
    ["Standard", "Parallel"],
  );
  const action = profiles[1].children[1];
  assert.equal(action.label, "Use Parallel");
  const changed = initial.change(action.target, action.next);
  assert.equal(changed.nodes[0].children[1].children[1].label, "Using Parallel");
  assert.equal(changed.nodes[1].figure.model.lanes[1].spans[0].start, 5);
  assert.equal(changed.nodes[1].figure.model.markers[0].at, 7);
  assert.equal(changed.nodes[2].figure.model.aggregate, "passed");
  assert.equal(initial.nodes[1].figure.model.markers[0].at, 11);
  assert.equal(initial.nodes[2].figure.model.aggregate, "failed");
  assert.deepEqual(resume(new Map([[action.target, action.next]])).nodes, changed.nodes);
});

test("empty filtered cards leave controls live; excessive expansion is atomic", () => {
  const repeat = {
    kind: "Repeat",
    props: { as: "r", data: op("?:", ref("all"), Array(255).fill("job"), []) },
    children: [{ kind: "Card", props: { title: ref("r") } }],
  };
  const nodes = [
    { kind: "Toggle", props: { value: ref("all"), onChange: "all" } },
    { kind: "Cards", children: [repeat] },
  ];
  const spec = { state: { all: false }, bindings: [], nodes };
  const { initial } = parse(spec).model;
  assert.equal(initial.nodes[1].kind, "Empty");
  assert.equal(initial.change("all", true), null);
  assert.equal(initial.nodes[0].value, false);
  repeat.props.data.args[1].pop();
  const next = parse(spec).model.initial.change("all", true);
  assert.equal(next.nodes[1].children.length, 254);
  assert.equal(next.change("all", false).nodes[1].kind, "Empty");
});

test("a growing view keeps edits by state name and recomputes later bindings and formulas", () => {
  const slider = view.nodes[0];
  const draft = parse({
    bindings: [],
    nodes: [slider, { kind: "Pending", props: { for: "Math" } }],
  }).model;
  const edits = new Map([["min", 20]]);
  assert.equal(draft.resume(edits).nodes[0].value, 20);
  assert.equal(draft.initial.nodes[1].component, "Math");
  const sealed = parse({
    state: { min: 5, factor: 2 },
    bindings: [["total", op("*", ref("min"), ref("factor"))]],
    nodes: [slider, { kind: "Math", props: { tex: op("+", "x=", ref("total")), display: false } }],
  }).model;
  const frame = sealed.resume(edits);
  assert.equal(frame.nodes[0].value, 20);
  assert.equal(frame.nodes[1].tex, "x=40");
  assert.equal(frame.nodes[1].display, false);
  assert.equal(frame.change("min", 10).nodes[1].tex, "x=20");
  assert.equal(sealed.initial.nodes[1].tex, "x=10");
  assert.equal(sealed.resume(new Map([["other", 10]])).change("other", 1), null);
  assert.equal(sealed.resume(new Map([["min", 99]])), sealed.initial);
});

test("a late calculation only rejects conflicting slider edits", () => {
  const state = { discount: 10, duration: 3 };
  const nodes = Object.keys(state).map((key) => ({
    kind: "Slider",
    props: { onChange: key, value: ref(key), label: key },
  }));
  const frame = parse({
    state,
    nodes: [...nodes, show(op("/", ref("discount"), ref("duration")))],
    bindings: [],
  }).model;
  const edits = new Map([
    ["duration", 0],
    ["discount", 25],
  ]);
  const resumed = frame.resume(edits);
  assert.deepEqual(resumed.nodes, frame.initial.change("discount", 25).nodes);
});

test("a non-formula expression does not hide the control that can repair it", () => {
  const model = parse({
    state: { min: 10, tex: "" },
    bindings: [],
    nodes: [view.nodes[0], { kind: "Math", props: { tex: ref("tex") } }],
  }).model;
  assert.equal(model.initial.nodes[1].text, "Formula unavailable");
  assert.equal(model.initial.change("min", 20).nodes[0].value, 20);
  assert.equal(model.initial.change("tex", "x^2").nodes[1].tex, "x^2");
});

test("mapping, scalar operations and the active branch are reevaluated on button changes", () => {
  const { initial } = parse({
    bindings: [
      ["times", op("map", [1, 2, 3], "n", op("*", ref("n"), ref("min")))],
      ["first", op("get", ref("times"), 0)],
    ],
    nodes: [
      { kind: "Button", props: { onClick: "min", next: op("-", ref("min"), 5), label: "Earlier" } },
      show(
        op(
          "?:",
          op("&&", op("!==", ref("min"), 0), op("!", false)),
          op("+", "Speed: ", op("/", 100, ref("first"))),
          "Empty",
        ),
      ),
      show(op("||", op("===", ref("min"), 0), op("%", ref("first"), 3))),
    ],
  }).model;
  assert.equal(initial.nodes[1].text, "Speed: 10");
  assert.equal(initial.nodes[2].text, "1");
  const changed = initial.change("min", initial.nodes[0].next);
  assert.equal(changed.nodes[1].text, "Speed: 20");
  assert.equal(changed.change("min", 0).nodes[1].text, "Empty");
});

test("do not activate unknown schemas, nonlocal operations or oversized expressions", () => {
  const bad = [
    { version: 2 },
    { state: { min: {} } },
    { nodes: [{ kind: "Script" }] },
    { nodes: [{ kind: "Pending" }] },
    { nodes: [{ kind: "Math", props: { tex: " " } }] },
    { nodes: [{ kind: "Math", props: { tex: "x", display: "true" } }] },
    { nodes: [{ kind: "Divider", children: [show(1)] }] },
    {
      nodes: [
        {
          kind: "BarChart",
          props: {
            data: Array.from({ length: 256 }, () => ({ x: "A", y: 1 })),
            x: "x",
            y: "y",
            unit: "z".repeat(2400),
          },
        },
      ],
    },
    { nodes: [{ kind: "Image", props: { src: "https://example.org/a", alt: "icon" } }] },
    { nodes: [{ kind: "Button", props: { label: "Save", onClick: "open", next: true } }] },
    { nodes: [{ kind: "Display", props: view }] },
    { nodes: [{ kind: "Button", props: { onClick: op("+", "mi", "n"), next: 1, label: "Go" } }] },
    {
      nodes: [
        {
          kind: "Cards",
          children: [{ kind: "Repeat", props: { as: "r", data: [1] }, children: [show(ref("r"))] }],
        },
      ],
    },
    {
      nodes: [
        {
          kind: "Repeat",
          props: { as: "r", data: [1] },
          children: [
            {
              kind: "Stack",
              children: [
                { kind: "Repeat", props: { as: "s", data: [1] }, children: [show(ref("s"))] },
              ],
            },
          ],
        },
      ],
    },
    { nodes: [show(ref("toString"))] },
    { nodes: [show(op("get", {}, "constructor"))] },
    { nodes: [show(op("get", [], "map"))] },
    { nodes: [show(op("call", "open"))] },
    { nodes: [show(op("/", 1, 0))] },
    { nodes: [show(op("?:", true, 1, op("filter", [1], "a", op("map", [2], "b", true))))] },
    { nodes: [show(Array.from({ length: 80 }).reduce((x) => op("!", x), false))] },
    { nodes: [show("漢".repeat(24000))] },
    { bindings: [["tooMany", Array(257).fill(0)]], nodes: [show(1)] },
    {
      bindings: Array.from({ length: 24 }, (_, i) => [
        String(i),
        i ? [ref(String(i - 1)), ref(String(i - 1))] : "x",
      ]),
      nodes: [show(1)],
    },
    {
      bindings: [
        ["items", Array(256).fill(0)],
        ["many", op("map", ref("items"), "x", Array(150).fill(0))],
      ],
      nodes: [show(1)],
    },
  ];
  for (const [index, patch] of bad.entries())
    assert.equal(parse(patch).kind, "fallback", String(index));
});

test("view Markdown renders formatting but no image, file or navigation actions", () => {
  const html = block(
    "**Build** [link](https://example.org) ![view](https://example.org/x.png) index.ts <em>text</em>",
    { localOnly: true },
  );
  assert.match(html, /<strong>Build<\/strong>/);
  assert.match(html, /view/);
  assert.doesNotMatch(html, /href=|data-markdown-image|data-file|<img|<em>/);
});

test("incremental assistantBlocks reuses committed views and preserves refs and replacements", () => {
  const parseStream = createAssistantBlocksParser();
  const sampleView = JSON.stringify({
    version: 1,
    type: "ui",
    nodes: [{ kind: "Text", props: {}, children: [{ kind: "Value", props: { value: "hi" } }] }],
  });
  const base = `See [guide][g].\n\n\`\`\`mekugi-view\n${sampleView}\n\`\`\`\n\nTail `;
  const first = parseStream(base);
  const second = parseStream(base + "more text\n\n[g]: https://example.com/guide\n");
  assert.ok(first && second);
  assert.strictEqual(second.parts[1], first.parts[1]);
  assert.match(block("[guide][g]", second.context), /https:\/\/example\.com\/guide/);

  // Replacement text that diverges resets committed prefix cleanly.
  const replaced = parseStream("Replaced plain text without views");
  assert.equal(replaced, undefined);
});

test("checklist, sources, resolved refs and host action buttons parse cleanly", () => {
  const parsed = parse(
    {
      version: 1,
      type: "ui",
      nodes: [
        {
          kind: "Checklist",
          props: {
            title: "Checks",
            items: ["Run tests", { label: "Sign", checked: true, detail: "GPG" }],
          },
        },
        {
          kind: "Sources",
          props: {
            items: [
              { label: "Spec", url: "https://example.com/spec" },
              { label: "Main", path: "src/main.rs", line: 12 },
            ],
          },
        },
        {
          kind: "Diff",
          props: { title: "src/main.rs", changeId: "a1", diff: "@@ -1 +1 @@\n-a\n+b" },
        },
        { kind: "Code", props: { path: "src/main.rs", lines: "1-2", text: "fn main() {}" } },
        { kind: "Image", props: { src: "/tmp/shot.png", alt: "Shot" } },
        {
          kind: "Button",
          props: {
            label: "Open file",
            action: { kind: "open_file", args: ["src/main.rs", 12] },
          },
        },
      ],
    },
    parseFigure,
  );
  const model = parsed?.initial ? parsed : parsed?.model;
  assert.ok(model);
  assert.equal(model.initial.nodes[0].kind, "Checklist");
  assert.equal(model.initial.nodes[1].kind, "Sources");
  assert.equal(model.initial.nodes[2].kind, "Diff");
  assert.equal(model.initial.nodes[3].kind, "Code");
  assert.equal(model.initial.nodes[4].kind, "Image");
  assert.equal(model.initial.nodes[4].local, true);
  assert.equal(model.initial.nodes[5].kind, "ActionButton");
  assert.deepEqual(model.initial.nodes[5].action, {
    kind: "open_file",
    path: "src/main.rs",
    line: 12,
  });
});

test("evaluates exponentiation and unary Math helpers", () => {
  const parsed = parseFigure(
    JSON.stringify({
      version: 1,
      type: "ui",
      state: { x: 2, y: 3 },
      bindings: [
        ["p", op("**", ref("x"), ref("y"))],
        ["r", op("round", op("abs", -4.5))],
        ["f", op("floor", 2.9)],
        ["c", op("ceil", 2.1)],
        ["t", op("trunc", -2.9)],
        ["s", op("sqrt", 9)],
      ],
      nodes: [
        {
          kind: "Text",
          children: [
            show(ref("p")),
            show("/"),
            show(ref("r")),
            show("/"),
            show(ref("f")),
            show("/"),
            show(ref("c")),
            show("/"),
            show(ref("t")),
            show("/"),
            show(ref("s")),
          ],
        },
      ],
    }),
  );
  const model = parsed?.initial ? parsed : parsed?.model;
  assert.ok(model);
  assert.equal(model.initial.nodes[0].text, "8/5/2/3/-2/3");
});
