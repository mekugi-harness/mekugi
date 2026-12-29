import { renderModules } from "../../test/render.mjs";
import assert from "node:assert/strict";
import { expect, test } from "bun:test";

const { load, render } = await renderModules();

// The agent view follows the page address from the moment it loads.
globalThis.location ??= new URL("http://localhost/");
globalThis.addEventListener ??= () => {};
const { default: EntryView } = await load("$lib/EntryView.svelte");
const { default: Transcript } = await load("$lib/Transcript.svelte");
const { commandValues, commandFileLookup, parseCommandLineRange, resolveCommandPath } =
  await load("$lib/command.ts");
const { editEntryPaths, isEditEntry, isView, responseText } = await load("$lib/kinds.ts");
const { preferences } = await load("$lib/preferences.svelte.ts");
const { buildFeed, hookRunToEntry, itemToEntry, streams } = await load("$lib/stream.svelte.ts");
// App reads the viewport both at module initialization and during SSR.
const desktop = () => ({ matches: true, addEventListener() {} });
const initialMedia = globalThis.matchMedia;
globalThis.matchMedia = desktop;
const { default: App } = await load("/src/App.svelte").finally(() => {
  globalThis.matchMedia = initialMedia;
});
const { hub, Machine } = await load("$lib/hub.svelte.ts");
const { default: ValueRow } = await load("$lib/ValueRow.svelte");

const view = (values, kind = "tool") =>
  render(EntryView, {
    props: { entry: { seq: 1, kind, values }, owner: "/root" },
  }).body;
const edit = (path, sources) => ({ kind: "op", verb: "Edit", path, sources, effect: true });
const tags = (html, name) => html.split(`>${name}<`).length - 1;
// Svelte class attributes may contain Tailwind selectors with a literal ">".
const text = (html) =>
  html.replace(/<!--[^]*?-->/g, "").replace(/<(?:[^>"']|"[^"]*"|'[^']*')*>/g, "");

test("assistant draft, async message and question bodies render the same interactive block", () => {
  const slider = { kind: "Slider", props: { label: "Years", value: { ref: "n" }, onChange: "n" } };
  const spec = { type: "ui", version: 1, state: { n: 1 }, nodes: [slider] };
  const draft = JSON.stringify({
    ...spec,
    nodes: [slider, { kind: "Pending", props: { for: "Math" } }],
  });
  const message = { type: "agentMessage", id: "one", text: "" };
  const question = "```mekugi-view\n" + JSON.stringify(spec) + "\n```\n\nHow long?";
  const asyncMessage = { ...message, text: question, delivery: "async" };
  for (const item of [
    { ...message, ui: { revision: 3, view: draft } },
    asyncMessage,
    { ...asyncMessage, questions: [{ id: "choose", question: "How long?" }] },
  ]) {
    const entry = itemToEntry(item, 1, 1, "turn", "/root", !!item.ui, "thread");
    const html = render(EntryView, { props: { entry, owner: "/root" } }).body;
    assert.equal(html.match(/type="range"/g)?.length, 1);
    if (item.ui) assert.match(html, /data-kind="Pending"/);
    assert.doesNotMatch(text(html), /mekugi-view|onChange/);
    if (!item.ui) assert.match(text(html), /How long\?/);
  }
});

test("transcript shows approval independently of command completion", () => {
  const rendered = ["pending", "approved", "approvedForSession", "denied", undefined].map(
    (approval) =>
      text(view([{ kind: "op", verb: "Run", code: "pwd", approval }]))
        .replace(/\s+/g, " ")
        .trim(),
  );
  expect(rendered).toMatchSnapshot();
});

test("roster renders the current action and edit counts for each agent", async () => {
  const { default: Roster } = await load("$lib/Roster.svelte");
  const agents = ["parser", "tests"].map((label, index) => ({
    thread: `child-${index}`,
    name: `/root/${label}`,
    label,
    depth: 1,
    state: "working",
    activity: index === 0 ? "Reading 1 file" : "Spawning parser",
  }));
  const html = render(Roster, {
    props: {
      roster: { total: agents.length, agents },
      lines: { "child-0": { Added: 7, Removed: 2 }, "child-1": { Added: 3, Removed: 5 } },
      selected: "/root",
      now: 0,
      onselect() {},
    },
  }).body;
  expect(
    Array.from(html.matchAll(/<li\b[^>]*>([\s\S]*?)<\/li>/g), ([, row]) =>
      text(row).replace(/\s+/g, " ").trim(),
    ),
  ).toMatchSnapshot();
});

test("sidebar shows machine restart and exhausted recovery states", () => {
  // Other files stub a narrow viewport, where the sidebar is a closed drawer.
  const media = globalThis.matchMedia;
  globalThis.matchMedia = desktop;
  const machine = new Machine("Build machine", "https://machine.example", "fixture", "build");
  const previous = hub.machines;
  hub.machines = [machine];
  try {
    const rendered = ["reconnecting", "disconnected"].map((state) => {
      machine.connection = state;
      const sidebar = render(App)
        .body.split("</nav>", 1)[0]
        .replace(/<!--[^]*?-->/g, "");
      return text(sidebar.match(/<ul aria-label="Execution machines"[^>]*>([^]*?)<\/ul>/)[1])
        .replace(/\s+/g, " ")
        .trim();
    });
    expect(rendered).toMatchSnapshot();
  } finally {
    hub.machines = previous;
    machine.close();
    globalThis.matchMedia = media;
  }
});

test("shared transcript values preserve repeated identities, reads and attachment members", () => {
  const entries = [
    {
      kind: "user",
      turn: 1,
      text: "User request",
      values: [{ kind: "text", body: "User request" }],
    },
    { kind: "text", text: "Same answer", values: [{ kind: "text", body: "Same answer" }] },
    { kind: "text", text: "Same answer", values: [{ kind: "text", body: "Same answer" }] },
    {
      kind: "tool",
      text: "Run\n```sh\nprintf once\n```",
      values: [{ kind: "op", verb: "Run", code: "printf once", lang: "sh" }],
    },
    { kind: "tool", values: [{ kind: "reads", verb: "Read", reads: [{ path: "source.go" }] }] },
    {
      kind: "attachments",
      values: [
        {
          kind: "attachments",
          verb: "Attach",
          label: "2 files, 1 skill",
          params: [
            { kind: "op", verb: "Attached", path: "attached.go", tail: ["retained file content"] },
            {
              kind: "op",
              verb: "Attached skill",
              label: "review",
              tail: ["retained skill content"],
            },
            {
              kind: "op",
              verb: "Attach failed",
              path: "missing.go",
              label: "not found",
              failed: true,
            },
          ],
        },
      ],
    },
  ];
  const html = entries
    .map(
      (entry, seq) =>
        render(EntryView, {
          props: {
            entry: { seq, agent: "/oneoff", ...entry },
            owner: "/oneoff",
          },
        }).body,
    )
    .join("");
  const rendered = text(html);
  assert.equal(rendered.split("User request").length - 1, 1);
  assert.equal(rendered.split("Same answer").length - 1, 2);
  assert.equal(rendered.split("printf once").length - 1, 1);
  for (const part of [
    "Read",
    "source.go",
    "attached.go",
    "review",
    "missing.go",
    "not found",
    "retained file content",
    "retained skill content",
  ])
    assert.ok(rendered.includes(part), part);
});

test("deferred JSON retains its formatted disclosure count", () => {
  const html = view([
    { kind: "op", verb: "Run", code: "{", lang: "json", fenced: true, codeLines: 4 },
  ]);
  assert.match(html, /4 lines/);
  assert.doesNotMatch(html, /1 line</);
});

test("deferred replies keep their authored summary and Details disclosure", () => {
  const html = render(EntryView, {
    props: {
      entry: {
        seq: 1,
        agent: "/root/child",
        kind: "reply",
        traffic: { kind: "message", from: "/root/child", to: "/root", incoming: true },
        autoContent: true,
        content: { attachment: "current", kind: "main", revision: 1, seq: 1 },
        values: [
          {
            kind: "message",
            from: "/root/child",
            to: "/root",
            body: "Supporting text.",
            summary: "A **compact summary**.",
          },
        ],
      },
      owner: "/root",
    },
  }).body;
  assert.match(html, /<strong>compact summary<\/strong>/);
  assert.match(html, /<summary[^>]*>Details<\/summary>/);
  assert.match(html, /data-slot="message"[^>]*data-ai-element="subagent"/);
  assert.match(html, /data-slot="trace-line"/);
});

test("a script opening with a blank line is headed by its first command", () => {
  const [value] = commandValues({
    type: "commandExecution",
    id: "heredoc",
    command: "bash -lc '\npython3 - <<PY\nprint(1)\nPY\n'",
    cwd: "/repo",
    status: "completed",
    exitCode: 0,
    display: {
      script: "\npython3 - <<'PY'\nprint(1)\nPY\n",
      segments: [],
      stepKinds: ["run"],
      stepSubjects: [null],
      stepDetails: [null],
      effectiveCwd: null,
    },
  });
  const line = text(view([value]))
    .replace(/\s+/g, " ")
    .trim();
  expect(line).toContain("Ran python3 - &lt;&lt;'PY' …");
});

test("a run of edits names its shared programs once and keeps each edit's own", () => {
  const html = view([
    { kind: "op", verb: "Run", code: "python3 - <<'PY'", lang: "bash" },
    edit("a.go", ["rm", "python3", "gofmt"]),
    edit("b.go", ["python3", "gofmt"]),
    edit("c.go", ["python3", "gofmt", "rm"]),
  ]);
  assert.match(html, />Via</);
  assert.match(html, /for all 3 files/);
  assert.equal(tags(html, "python3"), 1);
  assert.equal(tags(html, "gofmt"), 1);
  assert.equal(tags(html, "rm"), 2);
});

test("confirmed writer effects precede later pending, running and failed tests", () => {
  for (const state of [{ pending: true }, { running: true }, { exitCode: 2 }]) {
    const rendered = text(
      view([
        { kind: "op", verb: "Run", code: "python3 edit.py", lang: "bash" },
        { kind: "op", verb: "Run", code: "gofmt -w a.go", lang: "bash" },
        { ...edit("a.go", ["python3", "gofmt"]), label: "+13 -3" },
        { kind: "op", verb: "Run", code: "make test", lang: "bash", ...state },
      ]),
    );
    const positions = ["python3 edit.py", "gofmt -w a.go", "+13 −3", "make test"].map((part) =>
      rendered.indexOf(part),
    );
    assert.ok(
      positions.every((position) => position >= 0),
      rendered,
    );
    assert.deepEqual(
      positions.toSorted((a, b) => a - b),
      positions,
      rendered,
    );
  }
});

test("captured edits name their program once across the fold, apart from commands", () => {
  const creates = Array.from({ length: 12 }, (_, i) => ({
    ...edit(`/tmp/tree/file${i}.go`, ["cp"]),
    verb: "Create",
    effect: undefined,
    hiddenEdits: i === 10 ? 2 : undefined,
  }));
  const html = view([
    { kind: "op", verb: "Run", code: "cp -r src /tmp/tree", sources: ["cp"] },
    ...creates,
  ]);
  assert.match(html, /for all 12 files/);
  assert.match(html, /2 more files/);
  assert.equal(tags(html, "cp"), 2);
  assert.doesNotMatch(html, /ml-3 border-l/);
});

test("edits without a shared program keep their own", () => {
  const html = view([edit("a.go", ["rm"]), edit("b.go", ["gofmt"])]);
  assert.doesNotMatch(html, />Via</);
  assert.equal(tags(html, "rm"), 1);
  assert.equal(tags(html, "gofmt"), 1);
});

test("a wait reads as a collaboration line naming its targets", () => {
  streams.current.roster = {
    agents: [
      {
        name: "/root/detail-tests",
        label: "detail-tests",
        aliases: ["/root/detail-tests"],
        state: "working",
      },
      { name: "/root/review", label: "review", aliases: ["/root/review"], state: "done" },
    ],
  };
  const html = view(
    [
      {
        kind: "progress",
        body: "Waiting for",
        waits: [{ name: "/root/detail-tests" }, { name: "/root/review", status: "completed" }],
        waitTimeout: "10m0s",
        live: true,
      },
    ],
    "progress",
  );
  assert.match(html, /animate-blink/);
  assert.match(html, />detail-tests</);
  assert.match(html, />review</);
  assert.match(html, /: completed/);
  assert.match(html, /\(timeout 10m0s\)/);
  assert.doesNotMatch(html, /rounded-card border/);
  assert.doesNotMatch(html, /\/root\//);
});

test("traffic paints the published local recipient and start target", () => {
  streams.current.main = {
    order: [9],
    entries: {
      9: {
        seq: 9,
        identities: [{ name: "/root/worker", label: "worker", aliases: ["Main", "/root/worker"] }],
      },
    },
  };
  const html = render(EntryView, {
    props: {
      entry: {
        seq: 9,
        kind: "reply",
        agent: "/root/sender",
        traffic: { kind: "message", from: "/root/sender", to: "/root/worker", incoming: true },
        values: [{ kind: "message", from: "/root/sender", to: "Main", body: "Incoming message" }],
      },
      owner: "/root/worker",
    },
  }).body;
  assert.match(html, />worker</);
  assert.doesNotMatch(html, />Main<|>\/root</);
  const start = render(EntryView, {
    props: {
      entry: {
        seq: 9,
        kind: "start",
        assignment: true,
        agent: "/root/worker",
        traffic: { kind: "start", to: "/root/worker", detail: "started" },
        values: [{ kind: "start" }],
      },
      owner: "/root",
    },
  }).body;
  assert.match(start, />worker</);
  assert.match(start, /started/);
  assert.doesNotMatch(start, />main<|>Main<|→/);
  streams.current.main = { order: [], entries: {} };
});

test("delivered final answers retain both published endpoints", () => {
  streams.current.main = {
    order: [10],
    entries: {
      10: {
        seq: 10,
        identities: [
          { name: "/root/reviewer", label: "reviewer", aliases: ["/root/reviewer"] },
          { name: "/root/worker", label: "worker", aliases: ["/root/worker"] },
        ],
      },
    },
  };
  const html = render(EntryView, {
    props: {
      entry: {
        seq: 10,
        kind: "final",
        agent: "/root/reviewer",
        traffic: {
          kind: "final",
          from: "/root/reviewer",
          to: "/root/worker",
          detail: "finished",
          incoming: true,
        },
        values: [{ kind: "final", from: "/root/reviewer", to: "/root/worker", body: "Reviewed." }],
      },
      owner: "/root/worker",
    },
  }).body;
  assert.match(html, />reviewer<.*→.*>worker</s);
  streams.current.main = { order: [], entries: {} };
});

test("model listing and inspection render as agent progress rows without raw MCP", () => {
  for (const body of ["Listed 2 models", "Listed 1 model", "Inspected /root/worker"]) {
    const html = view([{ kind: "progress", from: "/root", body }], "progress");
    assert.match(html, /data-ai-element="agent-progress"/);
    assert.ok(html.includes(body));
    assert.doesNotMatch(html, /content|isError/);
  }
});

test("native collaboration uses published lifecycle, all recipients, and reported wait evidence", () => {
  const item = {
    type: "collabAgentToolCall",
    id: "operation",
    senderThreadId: "caller",
    receiverThreadIds: ["first", "second", "third"],
    status: "completed",
    agentsStates: { first: { status: "completed", message: "Reviewed the example." } },
  };
  const waited = itemToEntry({ ...item, tool: "wait" }, 1, 1, "turn");
  assert.deepEqual(waited.values[0].waits, [
    { name: "first", status: "completed" },
    { name: "second", status: undefined },
    { name: "third", status: undefined },
  ]);
  const html = view(waited.values, waited.kind);
  assert.match(html, /Waited for/);
  assert.match(html, /Reviewed the example/);
  const message = itemToEntry(
    { ...item, tool: "sendMessage", prompt: "Check the example." },
    2,
    1,
    "turn",
  );
  assert.deepEqual(message.traffic, {
    kind: "message",
    from: "caller",
    to: "first",
    otherRecipients: ["second", "third"],
    detail: "Message",
  });
  const completion = {
    type: "subAgentActivity",
    id: "finished",
    kind: "completed",
    agentPath: "/root/worker",
    agentThreadId: "worker",
  };
  const activity = { id: "activity", items: [completion] };
  assert.equal(buildFeed([activity]).entries[1].traffic.detail, "Completed · reply pending");
  const delivery = {
    id: "delivery",
    items: [
      {
        type: "agentMail",
        id: "reply",
        kind: "reply",
        completionActivityId: "finished",
        sender: "/root/worker",
        recipient: "/root",
        text: "Check complete.",
      },
    ],
  };
  const feed = buildFeed([activity, delivery]);
  assert.deepEqual(feed.order, [1]);
  assert.equal(feed.entries[1].traffic.detail, "Reply delivered");

  const emptyDelivery = {
    id: "empty-delivery",
    items: [
      {
        type: "agentMail",
        id: "empty-reply",
        kind: "reply",
        completionActivityId: "finished",
        sender: "/root/worker",
        recipient: "/root",
        text: "   \n",
      },
    ],
  };
  const emptyFeed = buildFeed([activity, emptyDelivery]);
  assert.deepEqual(emptyFeed.order, [1]);
  assert.equal(emptyFeed.entries[1].traffic.detail, "Reply delivered · no response");
  assert.equal(emptyFeed.entries[1].values[0].body, "");
  const emptyHtml = render(EntryView, {
    props: { entry: emptyFeed.entries[1], owner: "/root" },
  }).body;
  assert.match(text(emptyHtml), /worker\s*→\s*main\s*Reply delivered · no response/);
});

test("native collaboration and reset outcomes render in the transcript", () => {
  const items = [
    {
      type: "collabAgentToolCall",
      id: "wait",
      tool: "wait",
      status: "completed",
      senderThreadId: "/root",
      receiverThreadIds: ["worker", "contract"],
      agentsStates: { worker: { status: "completed" } },
      observation: {
        agentNames: ["/root/worker", "/root/contract"],
        wait: { mode: "all", wakeReason: "message", readyThreadIds: ["worker"] },
      },
    },
    {
      type: "collabAgentToolCall",
      id: "second-wait",
      tool: "wait",
      status: "inProgress",
      senderThreadId: "/root",
      receiverThreadIds: ["worker", "contract"],
      agentsStates: {},
      observation: {
        agentNames: ["/root/worker", "/root/contract"],
        wait: { mode: "all", readyThreadIds: ["worker"] },
      },
    },
    {
      type: "functionCallOutput",
      id: "prompt-sources",
      namespace: "context",
      name: "attachments",
      sourceReceipts: [
        { reference: "$review", diagnostic: null },
        { reference: "$commit", diagnostic: null },
      ],
      output: "These skill bodies are model input.",
    },
    {
      type: "functionCallOutput",
      id: "child-preload",
      namespace: "context",
      name: "preload",
      sourceReceipts: [{ reference: "@guide.md", diagnostic: null }],
      output: "These file bytes are model input.",
    },
    {
      type: "contextCompaction",
      id: "reload",
      summaryFree: true,
      contextTokens: 171300,
      contextWindow: 285000,
      startedAtMs: 1000,
      completedAtMs: 2120,
      sourceAcquisition: {
        purpose: "reload",
        sources: [
          { reference: "@guide.md", success: true },
          { reference: "@missing", success: false, diagnostic: "File not found." },
        ],
      },
    },
    {
      type: "agentMail",
      id: "reply",
      kind: "reply",
      sender: "/root/worker",
      recipient: "/root",
      text: "Fixed the bug.",
      sourceReceipts: [{ reference: "mchanges:amber1", diagnostic: null }],
    },
    {
      type: "agentMail",
      id: "assignment",
      kind: "assignment",
      sender: "/root/contract",
      recipient: "/root",
      text: "Review the retained transcript.",
    },
    {
      type: "agentMail",
      id: "failure",
      kind: "failed",
      sender: "/root/worker",
      recipient: "/root",
      text: "The review did not finish.",
    },
    {
      type: "contextResetOutcome",
      id: "reset",
      status: "failed",
      diagnostic: "The selection could not be reloaded.",
    },
  ];
  const rendered = items.map((item, index) => {
    const entry = itemToEntry(item, index, 1, "turn");
    const body = render(EntryView, {
      props: { entry, owner: "/root" },
    }).body;
    return text(body).replace(/\s+/g, " ").trim();
  });
  expect(rendered).toMatchSnapshot();
});

test("actual mailbox delivery shows the named participants and the authored reply", () => {
  const body = "## Summary\nFound the cause.\n\n## Details\nVerified the release gate.";
  const entry = itemToEntry(
    {
      type: "agentMail",
      kind: "reply",
      id: "amsg_reply",
      sender: "/root/worker",
      recipient: "/root",
      text: body,
      summary: "Found the cause.",
      details: "Verified the release gate.",
    },
    2,
    1,
    "turn",
  );
  const html = render(EntryView, {
    props: { entry, owner: "/root" },
  }).body;
  assert.match(text(html), /worker\s*→\s*main\s*Reply delivered\s*Found the cause/);
  assert.match(
    html,
    /<details[^>]*>\s*<summary[^>]*>Details<\/summary>.*Verified the release gate/s,
  );
  assert.equal(responseText(entry.kind, entry.text, entry.values[0].body), body);
});

test("complete one-line output stays visible without a disclosure", () => {
  const value = { kind: "op", verb: "Run", code: "printf ok", tail: ["ok"] };
  const html = render(ValueRow, { props: { value } }).body;
  assert.match(html, /<pre[^>]*>.*ok/s);
  assert.doesNotMatch(html, /aria-label="Output:/);
  for (const extra of [{ tail: ["first", "last"] }, { tailOmitted: 2 }]) {
    const folded = render(ValueRow, { props: { value: { ...value, ...extra } } }).body;
    assert.match(folded, /aria-label="Output:/);
    assert.match(folded, /data-slot="trace-collapsible-trigger"/);
    assert.match(folded, /aria-expanded="false"/);
    assert.doesNotMatch(folded, /<pre/);
  }
});

test("an inline program heads its row, followed by its interpreter", () => {
  const value = { kind: "op", verb: "Run", label: "· via `python3`", lang: "python", fenced: true };
  const oneLine = render(ValueRow, { props: { value: { ...value, code: "print(1)" } } }).body;
  assert.match(text(oneLine), /print\(1\) · via python3/);
  assert.doesNotMatch(oneLine, /<pre/);

  const program = render(ValueRow, {
    props: { value: { ...value, code: "import sys\nprint(1)\n" } },
  }).body;
  assert.match(text(program), /import sys … · via python3/);
  assert.match(program, /aria-label="Script: 2 lines"/);
  assert.doesNotMatch(program, /<pre/);

  // A long one-line program shows an excerpt, with its source behind the disclosure.
  const source = `print(${"1 + ".repeat(40)}1)`;
  const long = render(ValueRow, { props: { value: { ...value, code: source } } }).body;
  assert.ok(text(long).includes(`${source.slice(0, 80).trimEnd()} … · via python3`), text(long));
  assert.match(long, /aria-label="Script: 1 line"/);
  assert.doesNotMatch(long, /<pre/);
});

test("unreached commands render Skipped while retaining their command", () => {
  const value = { kind: "op", verb: "Run", code: "printf unreachable", lang: "bash" };
  const skipped = render(ValueRow, { props: { value: { ...value, skipped: true } } }).body;
  assert.match(skipped, />Skipped</);
  assert.doesNotMatch(skipped, />Run</);
  assert.match(skipped, /printf unreachable/);

  const completed = render(ValueRow, { props: { value } }).body;
  assert.match(completed, />Run</);
  assert.doesNotMatch(completed, />Skipped</);

  const pending = render(ValueRow, { props: { value: { ...value, pending: true } } }).body;
  assert.match(pending, />pending</);
  assert.match(pending, /opacity-55/);
  assert.doesNotMatch(pending, />Skipped</);
});

test("in-progress compound commands mark unconfirmed steps pending and dim them", () => {
  const values = commandValues({
    command: "cargo check && git add src/lib.rs && git commit -m 'msg'",
    cwd: "/repo",
    display: {
      segments: ["cargo check", "git add src/lib.rs", "git commit -m 'msg'"],
      stepKinds: ["unknown", "stage", "commit"],
      stepSubjects: [null, "src/lib.rs", "msg"],
    },
    status: "inProgress",
    exitCode: null,
    durationMs: null,
    aggregatedOutput: "Checking codex-core\n",
  });
  assert.equal(values.length, 4);
  assert.deepEqual(
    values.slice(0, 3).map((v) => ({ verb: v.verb, pending: v.pending, running: v.running })),
    [
      { verb: "Run", pending: true, running: undefined },
      { verb: "Stage", pending: true, running: undefined },
      { verb: "Commit", pending: true, running: undefined },
    ],
  );
  const exit = values[3];
  assert.equal(exit.batchExit, true);
  assert.equal(exit.verb, "Running");
  assert.equal(exit.running, true);
  assert.equal(exit.pending, undefined);

  const html = view(values);
  assert.equal((html.match(/opacity-55/g) ?? []).length, 3);
  assert.equal((html.match(/>pending</g) ?? []).length, 3);
  assert.match(html, />running</);
});

test("user messages compose Message with right alignment and retain marked content", () => {
  const html = render(EntryView, {
    props: {
      entry: { seq: 1, agent: "You", kind: "text", turn: 2, text: "A **message**." },
      owner: "/root",
    },
  }).body;
  assert.match(html, /data-slot="message" data-align="end"/);
  assert.match(html, /data-slot="message-header"/);
  assert.match(html, /<strong>message<\/strong>/);
  assert.match(html, /Turn 2/);
});

test("plain prompts need no Details but retained uploads, selections and images remain inspectable", async () => {
  const { textUploadSnapshot } = await load("$lib/attachments.ts");
  const prompt = { type: "text", text: "Review.", text_elements: [] };
  const source = textUploadSnapshot(
    [{ source: "textUpload", name: "app.ts", data: "let n=1" }],
    "id",
  );
  const renderPrompt = (...extra) => {
    const entry = itemToEntry(
      { type: "userMessage", id: "prompt", content: [prompt, ...extra] },
      1,
      1,
      "t1",
    );
    return render(Transcript, { props: { entries: [entry], onselect() {} } }).body;
  };
  assert.doesNotMatch(renderPrompt(), /aria-label="Details"/);
  for (const part of [
    { ...prompt, text: source },
    { type: "localImage", path: "/workspace/image.png" },
    {
      ...prompt,
      text: "[Selected 1]",
      text_elements: [{ byteRange: { start: 0, end: 12 }, placeholder: "[Selected 1]" }],
    },
  ])
    assert.match(renderPrompt(part), /aria-label="Details"/);
});

test("user messages keep unquoted text after an explicit quote, with or without attachments", () => {
  const quoteText = "> Quoted first line\n> Quoted second line\nWhere did it come from?";
  for (const withImage of [false, true]) {
    const content = [{ type: "text", text: quoteText, text_elements: [] }];
    if (withImage) content.push({ type: "localImage", path: "/workspace/shot.png" });
    const entry = itemToEntry({ id: "user", type: "userMessage", content }, 1, 1, "t1");
    const html = render(EntryView, {
      props: { entry, owner: "/root" },
    }).body;
    assert.match(
      html,
      /<blockquote>\s*<p>Quoted first line\nQuoted second line<\/p>\s*<\/blockquote>/,
    );
    assert.match(html, /<\/blockquote>\s*<p>Where did it come from\?/);
    if (withImage) assert.match(html, /<span[^>]+text-marker-image[^>]*>\[Image 1\]<\/span>/);
  }

  const entry = itemToEntry(
    { id: "reply", type: "agentMessage", text: quoteText, phase: null },
    2,
    1,
    "t1",
  );
  const html = render(EntryView, {
    props: { entry, owner: "/root" },
  }).body;
  assert.match(html, /Quoted second line\nWhere did it come from\?<\/p>\s*<\/blockquote>/);
});

test("reasoning streams visibly and folds only after completion", () => {
  const html = view([{ label: "A thought", body: "Reasoning body.", live: true }], "reasoning");
  assert.match(html, /data-ai-element="reasoning"/);
  assert.doesNotMatch(html, /Thinking|data-slot="trace-collapsible-trigger"/);
  assert.match(html, /Reasoning body/);
  assert.match(view([], "reasoning"), /<article hidden/);
  const empty = view([{ label: "A thought", body: "**A thought**" }], "reasoning");
  assert.match(empty, /data-slot="trace-line"/);
  assert.doesNotMatch(empty, /data-slot="trace-collapsible-trigger"/);
});

test("an untitled summary is titled by its first line and folds only further lines", () => {
  const row = (summary) =>
    render(EntryView, {
      props: {
        entry: itemToEntry({ id: "r", type: "reasoning", summary, content: [] }, 1, 1, "t"),
        owner: "/root",
      },
    }).body.replace(/<!--[^]*?-->/g, "");
  const single = row(["Scouring your 26 project worktrees to identify safe deletions"]);
  assert.match(
    single,
    /data-slot="trace-title"[^>]*>Scouring your 26 project worktrees to identify safe deletions</,
  );
  assert.doesNotMatch(single, /data-slot="trace-collapsible-trigger"/);

  const multi = row(["Checking worktrees\n\nTwo of them are still in use."]);
  assert.match(multi, /data-slot="trace-title"[^>]*>Checking worktrees</);
  assert.match(multi, /data-slot="trace-collapsible-trigger"/);
  assert.equal(multi.split("Checking worktrees").length - 1, 1);

  const list = itemToEntry(
    { id: "l", type: "reasoning", summary: ["- first\n- second"], content: [] },
    1,
    1,
    "t",
  );
  assert.equal(list.values?.[0]?.label, undefined);
});

test("native stream projections map reasoning, hooks, edits, imageView, and assistant replies", () => {
  const liveReasoning = itemToEntry(
    {
      id: "r1",
      type: "reasoning",
      summary: ["**Plan**\nFirst step", "**Verify**\nSecond step"],
      content: [],
    },
    1,
    1,
    "t1",
    "/root",
    true,
  );
  assert.equal(liveReasoning.kind, "reasoning");
  assert.equal(liveReasoning.values?.length, 2);
  assert.equal(liveReasoning.values?.[0]?.live, false);
  assert.equal(liveReasoning.values?.[1]?.live, true);
  assert.equal(liveReasoning.values?.[1]?.label, "Verify");

  const failedEdit = itemToEntry(
    {
      id: "fc-fail",
      type: "fileChange",
      status: "failed",
      changes: [{ path: "/workspace/b.go", kind: { type: "update" }, diff: "" }],
    },
    2,
    1,
    "t1",
  );
  assert.equal(isEditEntry(failedEdit), false);

  const okEdit = itemToEntry(
    {
      id: "fc-ok",
      type: "fileChange",
      status: "completed",
      changes: [
        { path: "/workspace/a.ts", kind: { type: "update" }, diff: "" },
        { path: "/workspace/z.ts", kind: { type: "update" }, diff: "" },
      ],
    },
    3,
    1,
    "t1",
  );
  assert.equal(isEditEntry(okEdit), true);
  assert.deepEqual(editEntryPaths(okEdit), ["/workspace/a.ts", "/workspace/z.ts"]);

  const img = itemToEntry(
    { id: "img1", type: "imageView", path: "/workspace/shot.png" },
    4,
    1,
    "t1",
  );
  assert.equal(isView(img), true);

  const switched = itemToEntry(
    { id: "sw1", type: "projectSwitch", from: "/src/api", to: "/src/web" },
    5,
    1,
    "t1",
  );
  assert.equal(switched?.kind, "tool");
  assert.deepEqual(switched?.values, [
    { kind: "op", verb: "Project", label: "`/src/api` → `/src/web`" },
  ]);
  const receipt = {
    type: "functionCallOutput",
    id: "code-mode-image:call-1:0",
    namespace: "functions",
    name: "image",
    output: "ab".repeat(32),
  };
  const inlineImage = itemToEntry(receipt, 1, 1, "turn");
  assert.equal(isView(inlineImage), true);
  assert.deepEqual(inlineImage.images, [receipt.output]);
  assert.equal(
    itemToEntry({ ...receipt, output: "https://example.com/image.png" }, 1, 1, "turn"),
    undefined,
  );
  const figureHelp = itemToEntry(
    {
      type: "functionCallOutput",
      id: "code-mode-figure-help:call-1",
      namespace: "functions",
      name: "figure_help",
      output: "",
    },
    1,
    1,
    "turn",
  );
  assert.equal(figureHelp?.kind, "tool");
  assert.deepEqual(figureHelp?.values, [
    { kind: "op", verb: "Checked", label: "visualization capabilities" },
  ]);
  assert.equal(
    itemToEntry(
      {
        type: "functionCallOutput",
        id: "other:call-1",
        namespace: "functions",
        name: "figure_help",
        output: "",
      },
      1,
      1,
      "turn",
    ),
    undefined,
  );
  const generated = itemToEntry(
    { id: "gen", type: "imageGeneration", status: "completed", result: "cGl4ZWxz" },
    5,
    1,
    "t1",
  );
  assert.equal(isView(generated), true);
  assert.deepEqual(generated.images, ["gen"]);

  const userImage = itemToEntry(
    {
      id: "user-image",
      type: "userMessage",
      content: [
        { type: "text", text: "Look at this.", text_elements: [] },
        { type: "image", url: "data:image/png;base64,AA==" },
      ],
    },
    6,
    1,
    "t1",
  );
  const userImageHtml = render(EntryView, {
    props: { entry: userImage, owner: "/root" },
  }).body;
  assert.match(userImageHtml, /\[Image 1\]/);
  assert.match(userImageHtml, /Loading image 1/);

  const spilledEntry = itemToEntry(
    {
      id: "user-spilled",
      type: "userMessage",
      spilledPath: "/tmp/mekugi-session-t1/user_messages/msg-a1b2c3d4",
      content: [{ type: "text", text: "LARGE_SECRET_BODY_" + "z".repeat(300), text_elements: [] }],
    },
    7,
    1,
    "t1",
  );
  const spilledHtml = render(EntryView, {
    props: { entry: spilledEntry, at: "", stamp: "", owner: "/root", ondetails: () => {} },
  }).body;
  assert.match(spilledHtml, /@\/tmp\/mekugi-session-t1\/user_messages\/msg-a1b2c3d4/);
  assert.match(spilledHtml, /LARGE_SECRET_BODY_z+…/);
  assert.match(spilledHtml, /318 B · 1 line/);
  assert.match(spilledHtml, /View full message/);
  assert.doesNotMatch(spilledHtml, new RegExp("z".repeat(150)));

  const reply = itemToEntry(
    { id: "msg1", type: "agentMessage", text: "Hello **world**", phase: null },
    5,
    1,
    "t1",
  );
  assert.equal(responseText(reply.kind, reply.text), "Hello **world**");

  const failedHook = hookRunToEntry(
    {
      id: "h1",
      eventName: "PreToolUse",
      handlerType: "command",
      executionMode: "sync",
      scope: "project",
      sourcePath: "/workspace/.mekugi/hooks/check.sh",
      source: "project",
      displayOrder: 0n,
      status: "failed",
      statusMessage: "lint failed",
      command: null,
      startedAt: 1700000000000n,
      completedAt: 1700000000500n,
      durationMs: 500n,
      entries: [{ kind: "stderr", text: "error on line 1" }],
    },
    6,
    "t1",
  );
  assert.equal(failedHook.kind, "hook");
  assert.equal(failedHook.outcome, "error");
  assert.equal(failedHook.values?.[0]?.hook?.hasError, true);
  assert.equal(failedHook.values?.[0]?.hook?.name, "check.sh");
  assert.deepEqual(failedHook.values?.[0]?.tail, ["error on line 1"]);

  const completedHook = hookRunToEntry(
    {
      id: "h-cmd",
      eventName: "Stop",
      handlerType: "command",
      executionMode: "sync",
      scope: "turn",
      sourcePath: "/home/yusing/.codex/hooks.json",
      source: "user",
      displayOrder: 0n,
      status: "completed",
      statusMessage: null,
      command: "/home/yusing/.codex/hooks/bin/ledger_stop_gate",
      startedAt: 1700000000n,
      completedAt: 1700000001n,
      durationMs: 25n,
      entries: [{ kind: "context", text: "gate context" }],
    },
    7,
    "t1",
  );
  assert.equal(
    completedHook.values?.[0]?.hook?.name,
    "/home/yusing/.codex/hooks/bin/ledger_stop_gate",
  );
  assert.match(
    completedHook.values?.[0]?.label ?? "",
    /\/home\/yusing\/\.codex\/hooks\/bin\/ledger_stop_gate/,
  );
  const completedHookHtml = render(EntryView, {
    props: { entry: completedHook, owner: "/root" },
  }).body;
  assert.match(completedHookHtml, /gate context/);
  assert.match(completedHookHtml, /bg-raised/);

  const hookRunItem = itemToEntry(
    {
      id: "hook:stop:0:/home/yusing/.codex/hooks.json:1",
      type: "hookRun",
      run: {
        id: "stop:0:/home/yusing/.codex/hooks.json",
        eventName: "Stop",
        handlerType: "command",
        executionMode: "sync",
        scope: "turn",
        sourcePath: "/home/yusing/.codex/hooks.json",
        source: "user",
        displayOrder: 0n,
        status: "blocked",
        statusMessage: null,
        command: "/home/yusing/.codex/hooks/bin/ledger_stop_gate",
        startedAt: 1700000000n,
        completedAt: 1700000001n,
        durationMs: 25n,
        entries: [{ kind: "feedback", text: "Task file unfinished" }],
      },
    },
    8,
    1,
    "t1",
  );
  assert.equal(hookRunItem?.kind, "hook");
  assert.equal(hookRunItem?.outcome, "error");
  assert.deepEqual(hookRunItem?.values?.[0]?.tail, ["Task file unfinished"]);
  const blockedHookHtml = render(EntryView, {
    props: { entry: hookRunItem, owner: "/root" },
  }).body;
  assert.match(blockedHookHtml, /Task file unfinished/);
  assert.match(blockedHookHtml, /bg-negative-tint/);

  const legacyHookPrompt = itemToEntry(
    {
      id: "legacy-hook",
      type: "hookPrompt",
      fragments: [
        { text: "Legacy gate feedback", hookRunId: "stop:0:/home/yusing/.codex/hooks.json" },
      ],
    },
    9,
    1,
    "t1",
  );
  assert.equal(legacyHookPrompt?.kind, "hook");
  assert.equal(legacyHookPrompt?.values?.[0]?.hook?.status, "blocked");
  assert.deepEqual(legacyHookPrompt?.values?.[0]?.tail, ["Legacy gate feedback"]);

  const dedupedFeed = buildFeed(
    [
      {
        id: "t1",
        rootTurnId: null,
        items: [
          {
            id: "hook:stop:0:1",
            type: "hookRun",
            run: {
              id: "stop:0",
              eventName: "Stop",
              handlerType: "command",
              executionMode: "sync",
              scope: "turn",
              sourcePath: "/home/yusing/.codex/hooks.json",
              source: "user",
              displayOrder: 0n,
              status: "blocked",
              statusMessage: null,
              command: "/home/yusing/.codex/hooks/bin/ledger_stop_gate",
              startedAt: 1700000000n,
              completedAt: 1700000001n,
              durationMs: 12n,
              entries: [{ kind: "feedback", text: "blocked once" }],
            },
          },
        ],
        itemsView: "full",
        status: "completed",
        error: null,
        startedAt: null,
        completedAt: null,
        durationMs: null,
      },
    ],
    "thread-1",
    new Set(),
    [
      {
        key: "stop:0:1",
        id: "stop:0",
        turnId: "t1",
        afterItemCount: 0,
        run: {
          id: "stop:0",
          eventName: "Stop",
          handlerType: "command",
          executionMode: "sync",
          scope: "turn",
          sourcePath: "/home/yusing/.codex/hooks.json",
          source: "user",
          displayOrder: 0n,
          status: "blocked",
          statusMessage: null,
          command: "/home/yusing/.codex/hooks/bin/ledger_stop_gate",
          startedAt: 1700000000n,
          completedAt: 1700000001n,
          durationMs: 12n,
          entries: [{ kind: "feedback", text: "blocked once" }],
        },
      },
    ],
  );
  assert.equal(dedupedFeed.order.length, 1);

  const feed = buildFeed(
    [
      {
        id: "t1",
        rootTurnId: null,
        items: [],
        itemsView: "full",
        status: "completed",
        error: null,
        startedAt: null,
        completedAt: null,
        durationMs: null,
      },
    ],
    "thread-1",
    new Set(),
    [
      {
        key: "h1:1",
        id: "h1",
        turnId: "t1",
        afterItemCount: 0,
        run: {
          id: "h1",
          eventName: "PreToolUse",
          handlerType: "command",
          executionMode: "sync",
          scope: "project",
          sourcePath: "/workspace/.mekugi/hooks/check.sh",
          source: "project",
          displayOrder: 0n,
          status: "failed",
          statusMessage: "first failed",
          command: null,
          startedAt: 1700000000000n,
          completedAt: 1700000000100n,
          durationMs: 100n,
          entries: [],
        },
      },
      {
        key: "h1:2",
        id: "h1",
        turnId: "t1",
        afterItemCount: 0,
        run: {
          id: "h1",
          eventName: "PreToolUse",
          handlerType: "command",
          executionMode: "sync",
          scope: "project",
          sourcePath: "/workspace/.mekugi/hooks/check.sh",
          source: "project",
          displayOrder: 0n,
          status: "completed",
          statusMessage: null,
          command: null,
          startedAt: 1700000001000n,
          completedAt: 1700000001100n,
          durationMs: 100n,
          entries: [],
        },
      },
    ],
  );
  assert.equal(feed.order.length, 2);
  assert.equal(feed.entries[1]?.kind, "hook");
  assert.equal(feed.entries[1]?.outcome, "error");
  assert.equal(feed.entries[2]?.kind, "hook");
  assert.equal(feed.entries[2]?.outcome, undefined);
  assert.notEqual(feed.entries[1]?.rowKey, feed.entries[2]?.rowKey);
});

test("Transcript respects Thoughts modes and filters hidden completed thought sections and timestamps", () => {
  const prevThoughts = preferences.thoughts;
  const prevHooks = preferences.hooks;
  try {
    const completedThought = itemToEntry(
      { id: "r-done", type: "reasoning", summary: ["**Old**\nDone reasoning"], content: [] },
      1,
      1,
      "t1",
      "/root",
      false,
    );
    completedThought.observed = Date.UTC(2026, 0, 1, 10, 0, 0);

    const mixedThought = itemToEntry(
      {
        id: "r-live",
        type: "reasoning",
        summary: ["**Earlier**\nCompleted section", "**Now**\nLive section"],
        content: [],
      },
      2,
      1,
      "t1",
      "/root",
      true,
    );
    mixedThought.observed = Date.UTC(2026, 0, 1, 10, 5, 0);

    preferences.setThoughts("hidden");
    const hiddenHtml = render(Transcript, {
      props: { entries: [completedThought, mixedThought] },
    }).body;
    assert.doesNotMatch(hiddenHtml, /Done reasoning/);
    assert.doesNotMatch(hiddenHtml, /Completed section/);
    assert.match(hiddenHtml, /Live section/);
    assert.match(hiddenHtml, /data-entry="2"/);

    preferences.setThoughts("collapsed");
    const collapsedHtml = render(Transcript, {
      props: { entries: [completedThought, mixedThought] },
    }).body;
    assert.match(collapsedHtml, /Done reasoning/);
    assert.match(collapsedHtml, /aria-expanded="false"/);
    assert.match(collapsedHtml.split("</button>").at(-1), /Live section/);

    preferences.setThoughts("expanded");
    const expandedHtml = render(Transcript, {
      props: { entries: [completedThought] },
    }).body;
    assert.match(expandedHtml, /Done reasoning/);
    assert.match(expandedHtml, /aria-expanded="true"/);
  } finally {
    preferences.setThoughts(prevThoughts);
    preferences.setHooks(prevHooks);
  }
});

test("edit rows abbreviate the workspace without hiding external destinations", () => {
  for (const [verb, path, shown] of [
    ["Edit", "/repo/src/main.ts", "src/main.ts"],
    ["Edit", "/repo-other/main.ts", "/repo-other/main.ts"],
    ["Move", "/repo/file => /other/file", "/repo/file => /other/file"],
  ]) {
    const html = render(ValueRow, {
      props: { value: { kind: "op", verb, path }, workspace: "/repo" },
    }).body;
    assert.ok(html.includes('title="' + path + '"'));
    assert.equal(
      text(html).replaceAll("&gt;", ">").replace(/\s+/g, " ").trim(),
      verb + " " + shown,
    );
  }
});

test("ValueRow omits workspace root workdir and renders relative subdirectory workdir", () => {
  const rootHtml = render(ValueRow, {
    props: {
      value: { kind: "op", verb: "Run", code: "pwd", lang: "bash", workdir: "/repo" },
      workspace: "/repo",
    },
  }).body;
  assert.doesNotMatch(text(rootHtml), /in \/repo/);

  const subHtml = render(ValueRow, {
    props: {
      value: { kind: "op", verb: "Run", code: "ls", lang: "bash", workdir: "/repo/apps/web" },
      workspace: "/repo",
    },
  }).body;
  assert.match(text(subHtml), /in apps\/web/);

  // Single-line file diff with foldSource opens a Source disclosure so users can inspect it.
  const oneLineCreate = render(ValueRow, {
    props: {
      value: {
        kind: "op",
        verb: "Create",
        path: "hello.txt",
        label: "+1 −0",
        code: "hello\n",
        lang: "diff",
        foldSource: true,
      },
      workspace: "/repo",
    },
  }).body;
  assert.match(oneLineCreate, /Source/);
});

test("itemToEntry outputs render cleanly through EntryView and ValueRow", () => {
  // Running commandExecution with exitCode: null must NOT render as failed or emit an empty exit tag.
  const runningCmd = itemToEntry(
    {
      id: "cmd-run",
      type: "commandExecution",
      command: "/bin/bash -lc 'sleep 1'",
      display: { script: "sleep 1", segments: [], effectiveCwd: null },
      cwd: "/repo",
      status: "inProgress",
      exitCode: null,
      durationMs: null,
      aggregatedOutput: null,
    },
    1,
    1,
    "t1",
  );
  const runningHtml = render(EntryView, {
    props: { entry: runningCmd, owner: "/root", workspace: "/repo" },
  }).body;
  assert.match(runningHtml, /sleep 1/);
  assert.match(runningHtml, />Running</);
  assert.doesNotMatch(runningHtml, /text-negative/);
  assert.doesNotMatch(runningHtml, /exit /);

  assert.equal(
    itemToEntry(
      {
        id: "cmd-true-probe",
        type: "commandExecution",
        command: "/bin/bash -lc 'true'",
        display: { script: "true", segments: [], effectiveCwd: null, omitFromTranscript: true },
        cwd: "/repo",
        status: "completed",
        exitCode: 0,
        durationMs: 1,
        commandActions: [],
        aggregatedOutput: "",
      },
      99,
      1,
      "t1",
    ),
    undefined,
  );
  assert.ok(
    itemToEntry(
      {
        id: "cmd-true-user",
        type: "commandExecution",
        source: "userShell",
        command: "/bin/bash -lc 'true'",
        display: { script: "true", segments: [], effectiveCwd: null },
        cwd: "/repo",
        status: "completed",
        exitCode: 0,
        durationMs: 1,
        commandActions: [],
        aggregatedOutput: "",
      },
      100,
      1,
      "t1",
    ),
  );

  const batch = itemToEntry(
    {
      id: "batch",
      type: "commandExecution",
      command: "/bin/bash -lc 'cd sub && cat a && skills-mgr get demo/references/check.md && date'",
      display: {
        script: "cd sub && cat a && skills-mgr get demo/references/check.md && date",
        effectiveCwd: "/repo/sub",
        segments: ["cat a", "skills-mgr get demo/references/check.md", "date"],
        stepKinds: ["read", "skill", "run"],
        stepSubjects: ["a", "demo/references/check.md", null],
      },
      cwd: "/repo",
      status: "failed",
      exitCode: -1,
      durationMs: 250,
      commandActions: [
        { type: "read", command: "cat a", name: "a", path: "/repo/a" },
        { type: "read", command: "cat b", name: "b", path: "/repo/b" },
      ],
      aggregatedOutput: "one\ntwo\nthree\nfour\nfive\na" + "é".repeat(300) + "\n",
    },
    2,
    1,
    "t1",
  );
  assert.deepEqual(
    batch.values.slice(0, 3).map((v) => v.code),
    ["a", "demo/references/check.md", "date"],
  );
  assert.ok(batch.values.every((v) => v.workdir === "/repo/sub"));
  assert.ok(batch.values.slice(0, 3).every((value) => !value.tail && value.exitCode == null));
  assert.deepEqual(
    batch.values.slice(0, 3).map((value) => value.verb),
    ["Read", "Skill", "Ran"],
  );
  const batchResult = batch.values.at(-1);
  assert.equal(batchResult.batchExit, true);
  assert.equal(batchResult.exitCode, -1);
  assert.equal(batchResult.failed, true);
  assert.equal(batchResult.duration, 250);
  assert.equal(batchResult.tail?.length, 5);
  assert.equal(batchResult.tailOmitted, 1);
  const batchHtml = render(EntryView, {
    props: { entry: batch, owner: "/root", workspace: "/repo" },
  }).body;
  assert.match(batchHtml, />Read<[\s\S]*>Skill<[\s\S]*>Ran</);
  assert.doesNotMatch(batchHtml, /cat a|skills-mgr get/);
  assert.match(batchHtml, /exit -1/);
  assert.match(batchHtml, /last 5 of 6 lines/);

  // Completed fileChange renders per-file op rows and Source disclosure through EntryView.
  const fileEdit = itemToEntry(
    {
      id: "fc-render",
      type: "fileChange",
      status: "completed",
      changes: [
        { path: "src/app.ts", kind: { type: "update" }, diff: "@@ -1 +1 @@\n-old\n+new\n" },
        { path: "hello.txt", kind: { type: "add" }, diff: "hello\n" },
      ],
    },
    2,
    1,
    "t1",
  );
  const editHtml = render(EntryView, {
    props: { entry: fileEdit, owner: "/root", workspace: "/repo" },
  }).body;
  assert.match(editHtml, /src\/app\.ts/);
  assert.match(editHtml, /hello\.txt/);
  assert.match(editHtml, /Source/);

  // mcpToolCall and dynamicToolCall render arguments disclosure and output/error tails.
  const mcpFail = itemToEntry(
    {
      id: "mcp-1",
      type: "mcpToolCall",
      server: "docs",
      tool: "lookup",
      status: "failed",
      arguments: { query: "stream" },
      result: null,
      error: { message: "connection refused" },
      durationMs: 120,
    },
    3,
    1,
    "t1",
  );
  const mcpHtml = render(EntryView, {
    props: { entry: mcpFail, owner: "/root" },
  }).body;
  assert.match(mcpHtml, /docs:lookup/);
  assert.match(mcpHtml, /Arguments/);
  assert.match(mcpHtml, /connection refused/);
  const mcpEnvelope = {
    arguments: { query: '{ "nested": true }' },
    result: {
      content: [
        { type: "text", text: "a short result" },
        { type: "resource", resource: { uri: "file:///doc", text: "evidence" } },
      ],
      structuredContent: { count: 2 },
      _meta: { continuation: "next" },
    },
    error: { message: "partial result" },
  };
  const mcpPartial = itemToEntry(
    {
      id: "mcp-2",
      type: "mcpToolCall",
      server: "docs",
      tool: "lookup",
      status: "failed",
      ...mcpEnvelope,
      durationMs: 12,
    },
    4,
    1,
    "t1",
  );
  assert.deepEqual(JSON.parse(mcpPartial.values[0].code), mcpEnvelope);
  assert.equal(mcpPartial.values[0].opaqueJSON, true);

  const dynTool = itemToEntry(
    {
      id: "dyn-1",
      type: "dynamicToolCall",
      namespace: "custom",
      tool: "ping",
      arguments: { target: "box" },
      status: "completed",
      contentItems: [
        { type: "inputText", text: "pong" },
        { type: "inputImage", imageUrl: "data:image/png;base64,AA==" },
        { type: "inputAudio", audioUrl: "data:audio/wav;base64,AA==" },
        { type: "inputAudio", audioUrl: "https://example.test/not-a-native-attachment" },
      ],
      success: true,
      durationMs: 15,
    },
    4,
    1,
    "t1",
  );
  const dynHtml = render(EntryView, {
    props: { entry: dynTool, owner: "/root" },
  }).body;
  assert.match(dynHtml, /custom:ping/);
  assert.deepEqual(dynTool.values[0].tail, ["pong", "[Audio unavailable]"]);
  assert.match(dynHtml, /<audio aria-label="Tool audio 1"[^>]*controls/);
  assert.doesNotMatch(dynHtml, /not-a-native-attachment/);
  assert.deepEqual(dynTool.images, ["data:image/png;base64,AA=="]);

  // contextCompaction renders compaction divider,
  // and subAgentActivity renders the structured subagent traffic card.
  const compact = itemToEntry({ id: "cmp-1", type: "contextCompaction" }, 5, 1, "t1");
  const compactHtml = render(EntryView, {
    props: { entry: compact, owner: "/root" },
  }).body;
  assert.match(compactHtml, /◉.*Context compacted/);
  const reset = itemToEntry(
    { id: "reset-1", type: "contextCompaction", summaryFree: true },
    5,
    1,
    "t1",
  );
  assert.equal(reset.values[0].label, "Context reset");
  assert.equal(reset.values[0].body, undefined);
  for (const [contextTokens, contextWindow, expected] of [
    [null, 285000, "Context reset"],
    [0, null, "Context reset at 0 tokens"],
    [42, 0, "Context reset at 42 tokens"],
    [125, 1000, "Context reset at 13% (125 tokens)"],
  ]) {
    const item = {
      type: "contextCompaction",
      id: "r",
      summaryFree: true,
      contextTokens,
      contextWindow,
    };
    assert.equal(itemToEntry(item, 6, 1, "t1").values[0].label, expected);
  }

  const sub = itemToEntry(
    {
      id: "sub-1",
      type: "subAgentActivity",
      kind: "started",
      agentPath: "/root/worker",
      agentThreadId: "worker-id",
      assignment: "Run tests",
    },
    7,
    1,
    "t1",
  );
  const subHtml = render(EntryView, {
    props: { entry: sub, owner: "/root" },
  }).body;
  assert.match(subHtml, /data-ai-element="subagent"/);
  assert.match(subHtml, /Run tests/);

  const execErr = itemToEntry(
    {
      id: "code-mode-error:call-1",
      type: "functionCallOutput",
      namespace: "functions",
      name: "exec",
      output: "SyntaxError: Unexpected token\n  at cell:1:12",
    },
    8,
    1,
    "t1",
  );
  assert.equal(execErr?.kind, "error");
  const errHtml = render(EntryView, {
    props: { entry: execErr, owner: "/root" },
  }).body;
  assert.match(errHtml, /exec script failed/);
  assert.match(errHtml, /SyntaxError: Unexpected token/);
  assert.doesNotMatch(errHtml, /functionCallOutput/);

  assert.equal(
    itemToEntry(
      {
        id: "call-2",
        type: "functionCallOutput",
        namespace: "functions",
        name: "other",
        output: "ok",
      },
      9,
      1,
      "t1",
    ),
    undefined,
  );
});

test("command step details restore Go-era read lines, search styling, and fallback text", () => {
  const multiRead = itemToEntry(
    {
      id: "cmd-reads",
      type: "commandExecution",
      command: 'mcat "src/my file.go" 1:2 "src/two.go" 3:4',
      cwd: "/workspace",
      status: "completed",
      exitCode: 0,
      display: {
        script: 'mcat "src/my file.go" 1:2 "src/two.go" 3:4',
        segments: ['mcat "src/my file.go" 1:2 "src/two.go" 3:4'],
        stepKinds: ["read"],
        stepSubjects: ["src/my file.go 1:2 src/two.go 3:4"],
        stepDetails: [
          {
            type: "reads",
            targets: [
              { path: "src/my file.go", ranges: ["1:2"] },
              { path: "src/two.go", ranges: ["3:4"] },
            ],
          },
        ],
        effectiveCwd: "/workspace",
      },
    },
    1,
    1,
    "t1",
  );
  assert.equal(multiRead.values[0].kind, "reads");
  assert.deepEqual(multiRead.values[0].reads, [
    { path: "src/my file.go", ranges: ["1:2"] },
    { path: "src/two.go", ranges: ["3:4"] },
  ]);
  const files = new Set([
    "/workspace/src/my file.go",
    "/workspace/src/two.go",
    "/workspace/src/a file.go",
    "/workspace/src/one.go",
    "/workspace/pkg/sub/rel.go",
  ]);
  const context = new Map([[commandFileLookup, () => ({ has: (path) => files.has(path) })]]);
  const readHtml = render(EntryView, {
    context,
    props: {
      entry: multiRead,
      owner: "/root",
      workspace: "/workspace",
    },
  }).body;
  // Each file renders on its own line with muted range and clickable target.
  assert.match(
    readHtml,
    /data-command-target="\/workspace\/src\/my file\.go"[^>]*data-command-range="1:2"/,
  );
  assert.match(
    readHtml,
    /data-command-target="\/workspace\/src\/two\.go"[^>]*data-command-range="3:4"/,
  );

  const fsRead = itemToEntry(
    {
      id: "code-mode-read:1",
      type: "commandExecution",
      command: "fs.readFile src/one.go pkg/sub/rel.go",
      cwd: "/workspace",
      status: "completed",
      exitCode: 0,
      display: {
        script: "fs.readFile src/one.go pkg/sub/rel.go",
        segments: [],
        stepKinds: ["read"],
        stepSubjects: ["src/one.go pkg/sub/rel.go"],
        stepDetails: [
          {
            type: "reads",
            targets: [
              { path: "src/one.go", ranges: [] },
              { path: "pkg/sub/rel.go", ranges: [] },
            ],
          },
        ],
      },
    },
    1,
    1,
    "t1",
  );
  assert.equal(fsRead.values[0].verb, "Read");
  assert.equal(fsRead.values[0].kind, "reads");
  assert.deepEqual(fsRead.values[0].reads, [{ path: "src/one.go" }, { path: "pkg/sub/rel.go" }]);
  const fsReadHtml = render(EntryView, {
    context,
    props: {
      entry: fsRead,
      owner: "/root",
      workspace: "/workspace",
    },
  }).body;
  assert.match(fsReadHtml, /data-command-target="\/workspace\/src\/one\.go"/);
  assert.match(fsReadHtml, /data-command-target="\/workspace\/pkg\/sub\/rel\.go"/);
  assert.match(readHtml, /<span[^>]*text-muted[^>]*>:1:2<\/span>/);
  assert.match(readHtml, /<span[^>]*text-muted[^>]*>:3:4<\/span>/);

  // Several ranges on one file expose each range independently alongside the file pill.
  const multiRange = itemToEntry(
    {
      id: "cmd-multi-range",
      type: "commandExecution",
      command: "mcat src/one.go 1:2 10:15",
      cwd: "/workspace",
      status: "completed",
      exitCode: 0,
      display: {
        script: "mcat src/one.go 1:2 10:15",
        segments: ["mcat src/one.go 1:2 10:15"],
        stepKinds: ["read"],
        stepSubjects: ["src/one.go 1:2 10:15"],
        stepDetails: [
          {
            type: "reads",
            targets: [{ path: "src/one.go", ranges: ["1:2", "10:15"] }],
          },
        ],
        effectiveCwd: "/workspace",
      },
    },
    2,
    1,
    "t1",
  );
  const multiRangeHtml = render(ValueRow, {
    context,
    props: {
      value: multiRange.values[0],
      workspace: "/workspace",
      hasSavedChange: (paths) => paths.includes("/workspace/src/one.go"),
      onchanges: () => {},
    },
  }).body;
  assert.match(
    multiRangeHtml,
    /data-command-target="\/workspace\/src\/one\.go"[^>]*title="\/workspace\/src\/one\.go"/,
  );
  assert.match(
    multiRangeHtml,
    /data-command-target="\/workspace\/src\/one\.go"[^>]*data-command-range="1:2"/,
  );
  assert.match(
    multiRangeHtml,
    /data-command-target="\/workspace\/src\/one\.go"[^>]*data-command-range="10:15"/,
  );
  // Saved Diff is offered as a separate button, never replacing the source range buttons.
  assert.match(multiRangeHtml, /data-command-diff="\/workspace\/src\/one\.go"/);

  // Search retains query and targets separately with distinct styling; directories and globs stay text.
  const searchEntry = itemToEntry(
    {
      id: "cmd-search",
      type: "commandExecution",
      command: 'rg needle "src/a file.go" codex-rs/ CONTEXT*',
      cwd: "/workspace",
      status: "completed",
      exitCode: 0,
      display: {
        script: 'rg needle "src/a file.go" codex-rs/ CONTEXT*',
        segments: ['rg needle "src/a file.go" codex-rs/ CONTEXT*'],
        stepKinds: ["search"],
        stepSubjects: ['needle "src/a file.go" codex-rs/ CONTEXT*'],
        stepDetails: [
          {
            type: "search",
            query: "needle",
            targets: ["src/a file.go", "codex-rs/", "CONTEXT*"],
          },
        ],
        effectiveCwd: "/workspace",
      },
    },
    3,
    1,
    "t1",
  );
  assert.deepEqual(searchEntry.values[0].search, {
    query: "needle",
    targets: ["src/a file.go", "codex-rs/", "CONTEXT*"],
  });
  const searchHtml = render(ValueRow, {
    context,
    props: {
      value: searchEntry.values[0],
      workspace: "/workspace",
    },
  }).body;
  assert.match(searchHtml, /<code class="text-accent">needle<\/code>/);
  assert.match(searchHtml, /data-command-target="\/workspace\/src\/a file\.go"/);
  assert.match(searchHtml, /<code class="tool-operand">codex-rs\/<\/code>/);
  assert.match(searchHtml, /<code class="tool-operand">CONTEXT\*<\/code>/);
  assert.doesNotMatch(searchHtml, /data-command-target="[^"]*codex-rs/);
  assert.doesNotMatch(searchHtml, /data-command-target="[^"]*CONTEXT/);

  // Relative paths resolve against command effectiveCwd, not the workspace root.
  const subdirRead = commandValues({
    id: "cmd-sub",
    type: "commandExecution",
    command: "mcat rel.go 5:9",
    cwd: "/workspace",
    status: "completed",
    exitCode: 0,
    display: {
      script: "mcat rel.go 5:9",
      segments: ["mcat rel.go 5:9"],
      stepKinds: ["read"],
      stepSubjects: ["rel.go 5:9"],
      stepDetails: [{ type: "reads", targets: [{ path: "rel.go", ranges: ["5:9"] }] }],
      effectiveCwd: "/workspace/pkg/sub",
    },
  });
  const subdirHtml = render(ValueRow, {
    context,
    props: {
      value: subdirRead[0],
      workspace: "/workspace",
      hasSavedChange: (paths) => paths.includes("/workspace/pkg/sub/rel.go"),
      onchanges: () => {},
    },
  }).body;
  assert.match(
    subdirHtml,
    /data-command-target="\/workspace\/pkg\/sub\/rel\.go"[^>]*data-command-range="5:9"/,
  );
  assert.match(subdirHtml, /data-command-diff="\/workspace\/pkg\/sub\/rel\.go"/);

  // Non-file operands (skills, directories, command -v, msymbol def) remain plain text.
  for (const [id, script, kind, target] of [
    ["skill", "skills-mgr get commit", "skill", "commit"],
    ["list-dir", "ls src/", "list", "src/"],
    ["list-dot", "ls", "list", "."],
    ["cmd-v", "command -v rg", "inspect", "rg"],
    ["msym", "msymbol def Foo src/a.go", "read", "Foo src/a.go"],
  ]) {
    const vals = commandValues({
      id,
      type: "commandExecution",
      command: script,
      cwd: "/workspace",
      status: "completed",
      exitCode: 0,
      display: {
        script,
        segments: [script],
        stepKinds: [kind],
        stepSubjects: [target],
        stepDetails: [{ type: "reads", targets: [{ path: target, ranges: [] }] }],
        effectiveCwd: "/workspace",
      },
    });
    const html = render(ValueRow, {
      context,
      props: { value: vals[0], workspace: "/workspace" },
    }).body;
    assert.doesNotMatch(html, /data-command-target/, `non-file ${id} should stay text`);
    assert.ok(text(html).includes(target), `non-file ${id} should remain readable`);
  }

  // Fallback text without stepDetails remains readable.
  const fallback = commandValues({
    id: "cmd-fallback",
    type: "commandExecution",
    command: "cat legacy.go",
    cwd: "/workspace",
    status: "completed",
    exitCode: 0,
    display: {
      script: "cat legacy.go",
      segments: ["cat legacy.go"],
      stepKinds: ["read"],
      stepSubjects: ["legacy.go"],
      effectiveCwd: "/workspace",
    },
  });
  const fallbackHtml = render(ValueRow, {
    props: { value: fallback[0], workspace: "/workspace" },
  }).body;
  assert.match(text(fallbackHtml), /legacy\.go/);

  // Direct helper edge cases.
  assert.deepEqual(parseCommandLineRange("1:20"), { first: 1, last: 20 });
  assert.deepEqual(parseCommandLineRange("7"), { first: 7, last: 7 });
  assert.equal(parseCommandLineRange("0:5"), undefined);
  assert.equal(parseCommandLineRange("20:10"), undefined);
  assert.equal(
    resolveCommandPath("../shared.go", "/workspace/pkg/sub", "/workspace"),
    "/workspace/pkg/shared.go",
  );
  assert.equal(resolveCommandPath("a.go", "pkg/sub", "/workspace"), "/workspace/pkg/sub/a.go");
  assert.equal(resolveCommandPath("/abs/x.go", "/workspace/pkg", "/workspace"), "/abs/x.go");
  assert.equal(
    resolveCommandPath("~/.agents/memories/../CORE.md", "/workspace/pkg", "/workspace"),
    "~/.agents/CORE.md",
  );
  assert.equal(resolveCommandPath("~", "/workspace/pkg", "/workspace"), "~");
  assert.equal(
    resolveCommandPath("~/../other.txt", "/workspace/pkg", "/workspace"),
    "~/../other.txt",
  );
  assert.equal(resolveCommandPath("a.go", "/workspace/pkg ", "/workspace"), "/workspace/pkg /a.go");
});

test("attachment Details resolve only the selected item's retained content", async () => {
  const { default: DetailsPanel } = await load("$lib/DetailsPanel.svelte");
  const machine = { id: "fixture" };
  const old = streams.current;
  const image = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";
  const item = {
    type: "functionCallOutput",
    id: "context-1",
    namespace: "context",
    name: "attachments",
    output: [
      { type: "input_text", text: "skip café-tail" },
      { type: "input_image", image_url: image, detail: "low" },
      { type: "input_image", file_id: "expired-file-id" },
      { type: "input_image", image_url: "/outside/not-a-source" },
      { type: "input_image", image_url: "https://invalid.example/private" },
    ],
    sourceReceipts: [
      { reference: "@note", content: { type: "output", part: 0, start: 5, end: 10 } },
      { reference: "@note", content: { type: "output", part: 0, start: 11, end: 15 } },
      { reference: "pixel.gif", content: { type: "image", part: 1 } },
      { reference: "expired", content: { type: "image", part: 2 } },
      { reference: "path", content: { type: "image", part: 3 } },
      { reference: "remote", content: { type: "image", part: 4 } },
      { reference: "split", content: { type: "output", part: 0, start: 9, end: 10 } },
      { reference: "empty", content: { type: "output", part: 0, start: 0, end: 0 } },
      { reference: "missing", diagnostic: "File not found." },
    ],
  };
  const inspect = (selected, thread = "main") => {
    const entry = itemToEntry(selected, 1, 1, "turn");
    streams.current = {
      threadId: "main",
      machine,
      activityDetailsItem(turnId, id) {
        assert.equal(turnId, "turn");
        assert.equal(id, selected.id);
        return selected;
      },
    };
    return render(DetailsPanel, { props: { entry, machine, thread, onclose() {} } }).body;
  };
  try {
    const html = inspect(item);
    assert.ok(html.includes(image));
    assert.doesNotMatch(
      html,
      /expired-file-id|outside|invalid\.example|skip|image_url|sourceReceipts/,
    );
    assert.doesNotMatch(inspect(item, "another-thread"), /pixel.gif|café|base64/);
    assert.doesNotMatch(JSON.stringify(itemToEntry(item, 1, 1, "turn")), /café|base64/);
    const preview = { reference: "@log", content: { type: "preview", text: "earlier", bytes: 42 } };
    expect(
      [
        html,
        inspect({
          ...item,
          output: "α saved",
          sourceReceipts: [
            { reference: "$skill", content: { type: "output", part: null, start: 3, end: 8 } },
            { reference: "legacy" },
          ],
        }),
        inspect({ ...item, sourceReceipts: undefined }),
        inspect({
          type: "agentMail",
          id: "mail",
          sender: "/root/worker",
          recipient: "/root",
          kind: "message",
          text: "See log.",
          sourceReceipts: [preview],
        }),
        inspect({
          type: "contextCompaction",
          id: "reset",
          summaryFree: true,
          sourceAcquisition: { purpose: "reload", sources: [{ ...preview, success: true }] },
        }),
      ].map((body) => text(body).replace(/\s+/g, " ").trim()),
    ).toMatchSnapshot();
  } finally {
    streams.current = old;
  }
});

test("DetailsPanel renders copy buttons for each code block", async () => {
  const { default: DetailsPanel } = await load("$lib/DetailsPanel.svelte");
  const machine = { id: "fixture" };
  const old = streams.current;
  const inspect = (selected) => {
    const entry = itemToEntry(selected, 1, 1, "turn");
    streams.current = {
      threadId: "main",
      machine,
      activityDetailsItem: () => selected,
      approvalForItem: () => undefined,
    };
    return render(DetailsPanel, { props: { entry, machine, thread: "main", onclose() {} } }).body;
  };
  try {
    const cmdHtml = inspect({
      type: "commandExecution",
      id: "cmd-copy",
      command: "echo hi",
      cwd: "/repo",
      status: "completed",
      aggregatedOutput: "hi\n",
      exitCode: 0,
      durationMs: 10,
      commandActions: [],
    });
    assert.equal((cmdHtml.match(/aria-label="Copy code"/g) ?? []).length, 1);
    assert.equal((cmdHtml.match(/aria-label="Copy output"/g) ?? []).length, 1);

    const diffHtml = inspect({
      type: "fileChange",
      id: "diff-copy",
      status: "completed",
      changes: [
        { path: "a.ts", kind: { type: "update" }, diff: "@@ -1 +1 @@\n-a\n+b" },
        { path: "b.ts", kind: { type: "update" }, diff: "@@ -1 +1 @@\n-c\n+d" },
      ],
    });
    assert.equal((diffHtml.match(/aria-label="Copy code"/g) ?? []).length, 2);

    const srcHtml = inspect({
      type: "functionCallOutput",
      id: "src-copy",
      namespace: "context",
      name: "attachments",
      sourceReceipts: [
        { reference: "a.txt", content: { type: "preview", text: "alpha", bytes: 5 } },
        { reference: "b.txt", content: { type: "preview", text: "beta", bytes: 4 } },
      ],
    });
    assert.equal((srcHtml.match(/aria-label="Copy code"/g) ?? []).length, 2);
  } finally {
    streams.current = old;
  }
});

const transcript = (values) =>
  render(Transcript, {
    props: { entries: [{ kind: "tool", seq: 1, values }] },
  }).body;
const tool = (verb, extra) => ({
  kind: "tool",
  values: [{ kind: "op", verb, exitCode: 0, workdir: "/repo", ...extra }],
});
const renderTools = (entries) =>
  render(Transcript, {
    props: {
      entries: entries.map((entry, seq) => ({
        turnId: "turn",
        agent: "/root",
        content: { itemId: String(seq) },
        seq,
        ...entry,
      })),
      onselect() {},
    },
  }).body;
const summaries = (html) =>
  [...html.matchAll(/<summary[^>]*>([^]*?)<\/summary>/g)].map((m) => text(m[1]).trim());

test("only a complete successful inspection batch folds, with all steps and output kept", () => {
  const values = commandValues({
    command: "cat a && rg token b",
    cwd: "/repo",
    display: {
      segments: ["cat a", "rg token b"],
      stepKinds: ["read", "search"],
      stepSubjects: ["a", "token"],
    },
    status: "completed",
    exitCode: 0,
    aggregatedOutput: "the combined output",
  });
  const summary = /<details[^>]*>\s*<summary[^>]*>[^]*?1 read step · 1 search step/;
  const folded = transcript(values);
  assert.match(folded, summary);
  // Closed activity details defer mounting member rows until opened.
  assert.doesNotMatch(text(folded), /the combined output/);
  const previous = preferences.tools;
  try {
    preferences.tools = "expanded";
    const expanded = transcript(values);
    assert.match(text(expanded), /Read.*a.*Search.*token/s);
    assert.match(text(expanded), /the combined output/);
  } finally {
    preferences.tools = previous;
  }
  const [read, search, exit] = values;
  for (const result of [
    { exitCode: undefined },
    { exitCode: 1 },
    { failed: true },
    { running: true },
    { approval: "pending" },
    { approval: "approved" },
  ]) {
    assert.doesNotMatch(transcript([read, search, { ...exit, ...result }]), summary);
  }
  for (const step of [
    { workdir: "/other" },
    { live: true },
    { skipped: true },
    { pending: true },
    { verb: "Ran" },
    { approval: "approvedForSession" },
  ]) {
    assert.doesNotMatch(transcript([read, { ...search, ...step }, exit]), summary);
  }
  assert.doesNotMatch(transcript([...values, edit("a", ["sed"])]), summary);
});

test("tool activity groups adjacent successes and preserves individual details", () => {
  const previous = preferences.tools;
  try {
    const read = tool("Read", { code: "notes.md" });
    const search = tool("Search", { code: "needle" });
    const run = tool("Ran", { code: "git log" });
    const entries = [read, search, tool("List"), tool("Inspect"), tool("Skill"), run];
    preferences.tools = "auto";
    const grouped = renderTools(entries);
    expect(summaries(grouped)).toMatchSnapshot();
    // Collapsed activity members are lazy-mounted on open; only the ungrouped run renders eagerly.
    assert.doesNotMatch(text(grouped), /notes\.md|needle/);
    assert.match(text(grouped), /git log/);
    assert.equal((grouped.match(/aria-label="Details"/g) ?? []).length, 1);
    for (const different of [
      { turnId: "next" },
      { agent: "child" },
      tool("Search", { workdir: "/elsewhere" }),
    ]) {
      assert.equal(summaries(renderTools([read, { ...search, ...different }])).length, 2);
    }
    const web = { type: "webSearch", id: "web", query: "docs" };
    assert.deepEqual(summaries(renderTools([itemToEntry(web, 1, 1, "turn", "/root", true)])), []);
    assert.deepEqual(summaries(renderTools([itemToEntry(web, 1, 1, "turn")])), ["1 search step"]);
    preferences.tools = "expanded";
    const expanded = renderTools(entries);
    assert.deepEqual(summaries(expanded), []);
    assert.match(text(expanded), /notes.md.*needle.*git log/s);
    assert.equal((expanded.match(/aria-label="Details"/g) ?? []).length, 6);
    preferences.tools = "compact";
    assert.deepEqual(summaries(renderTools(entries)), ["6 tool calls"]);
    for (const boundary of [
      { kind: "reply", text: "Update" },
      { ...run, running: true },
      tool("Ran", { exitCode: 1 }),
      tool("Ran", { exitCode: undefined }),
      tool("Call", { failed: true }),
      tool("Ran", { approval: "approved" }),
      tool("Ran", { approval: "pending" }),
      tool("Ran", { skipped: true }),
    ]) {
      assert.deepEqual(summaries(renderTools([read, boundary, search])), [
        "1 tool call",
        "1 tool call",
      ]);
    }
    assert.deepEqual(summaries(renderTools([tool("Call"), tool("Edit", { path: "a" })])), [
      "1 tool call · 1 edit",
    ]);
  } finally {
    preferences.tools = previous;
  }
});

test("timestamp modes retain the prompt time, suppress adjacent duplicates and respect Off", () => {
  const previous = preferences.timestamps;
  const entries = [0, 1, 1].map((minute, seq) => ({
    seq: seq + 1,
    kind: "text",
    text: "Example",
    turn: seq === 0 ? 1 : undefined,
    observed: Date.UTC(2026, 0, 1, 10, minute),
  }));
  try {
    for (const mode of ["auto", "hover", "off"]) {
      preferences.setTimestamps(mode);
      const html = render(Transcript, { props: { entries } }).body;
      const times = html.match(/<time [^>]*>/g) ?? [];
      assert.equal(times.length, mode === "off" ? 0 : 2);
    }
  } finally {
    preferences.setTimestamps(previous);
  }
});

test("PromptBubble renders delivery states and Transcript hides them on newer visible rows", async () => {
  const { default: PromptBubble } = await load("$lib/PromptBubble.svelte");
  const baseEntry = { seq: 1, turn: 1, kind: "user", itemId: "u1", text: "Hello" };

  assert.doesNotMatch(
    render(PromptBubble, { props: { entry: baseEntry } }).body,
    /data-delivery-state=/,
  );
  for (const [state, label, toneClass] of [
    ["sending", "Sending", "text-muted"],
    ["sent", "Sent", "text-muted"],
    ["delivered", "Delivered", "text-muted"],
    ["read", "Read", "text-accent-ink"],
    ["failed", "Failed", "text-negative"],
  ]) {
    const html = render(PromptBubble, {
      props: {
        entry: baseEntry,
        delivery: { state, error: state === "failed" ? "boom" : undefined },
      },
    }).body;
    assert.match(html, new RegExp(`data-delivery-state="${state}"`));
    assert.match(html, new RegExp(`>${label}<`));
    assert.match(html, new RegExp(toneClass));
    if (state === "failed") assert.match(html, /title="boom"/);
  }

  const fakeTranscript = {
    latestDelivery: { clientId: "c1", itemId: "u1", turnId: "t1", state: "read" },
    entry: () => undefined,
  };
  const userEntry = { seq: 1, turn: 1, turnId: "t1", kind: "user", itemId: "u1", text: "Hello" };
  const emptyReasoning = {
    seq: 2,
    turn: 1,
    turnId: "t1",
    kind: "reasoning",
    itemId: "r1",
    values: [],
  };
  const replyEntry = {
    seq: 3,
    turn: 1,
    turnId: "t1",
    kind: "assistant",
    itemId: "a1",
    text: "Hi!",
  };

  // Empty reasoning is filtered out, so Read stays visible on the user message.
  const whileHiddenReasoning = render(Transcript, {
    props: { entries: [userEntry, emptyReasoning], transcript: fakeTranscript },
  }).body;
  assert.match(whileHiddenReasoning, /data-delivery-state="read"/);

  // A newer visible row hides the indicator completely.
  const afterReply = render(Transcript, {
    props: { entries: [userEntry, replyEntry], transcript: fakeTranscript },
  }).body;
  assert.doesNotMatch(afterReply, /data-delivery-state=/);

  // An earlier user message never shows the indicator after a newer user message arrives.
  const newerUser = { seq: 4, turn: 2, turnId: "t2", kind: "user", itemId: "u2", text: "Again" };
  const twoUsers = render(Transcript, {
    props: { entries: [userEntry, replyEntry, newerUser], transcript: fakeTranscript },
  }).body;
  assert.doesNotMatch(twoUsers, /data-delivery-state=/);

  // Synthetic initial prompt bubble before sendInput runs renders Sending.
  const syntheticFirst = render(Transcript, {
    props: {
      entries: [{ seq: -1, position: -1, turn: 1, kind: "user", text: "First prompt" }],
      transcript: { latestDelivery: undefined, entry: () => undefined },
    },
  }).body;
  assert.match(syntheticFirst, /data-delivery-state="sending"/);

  // Synthetic row without itemId does not match an unbound latestDelivery via undefined === undefined.
  const syntheticUnbound = render(Transcript, {
    props: {
      entries: [{ seq: -1, position: -1, turn: 1, kind: "user", text: "First prompt" }],
      transcript: {
        latestDelivery: { clientId: "c-unbound", state: "sent" },
        entry: () => undefined,
      },
    },
  }).body;
  assert.match(syntheticUnbound, /data-delivery-state="sending"/);

  // Hidden thoughts preference keeps delivery state visible on the latest user message.
  const previousThoughts = preferences.thoughts;
  preferences.thoughts = "hidden";
  try {
    const visibleReasoning = {
      seq: 2,
      turn: 1,
      turnId: "t1",
      kind: "reasoning",
      itemId: "r2",
      values: [{ kind: "reasoning", label: "Thinking", body: "Considering options" }],
    };
    const withHiddenThoughts = render(Transcript, {
      props: { entries: [userEntry, visibleReasoning], transcript: fakeTranscript },
    }).body;
    assert.match(withHiddenThoughts, /data-delivery-state="read"/);
  } finally {
    preferences.thoughts = previousThoughts;
  }
});
