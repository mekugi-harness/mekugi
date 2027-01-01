import { observeEffects, trackDerived } from "../../test/reactivity.svelte.ts";
import { renderModules } from "../../test/render.mjs";
import assert from "node:assert/strict";
import { test } from "bun:test";

globalThis.location ??= new URL("http://localhost/");
globalThis.addEventListener ??= () => {};

// Load client-compiled reactive stores directly via test/svelte.mjs preload.
const { Stream } = await import("./stream.svelte.ts");
const { AcpStreamAdapter } = await import("./acp-stream.svelte.ts");
const { appendAcpUserMessage, createAcpProjectionState } = await import("./acp-projection.ts");
const { cachedHighlight, needsAsyncHighlight } = await import("./highlight.ts");

// Load Svelte components through SSR Vite server for HTML assertions.
const { load, render } = await renderModules();
const { default: EntryView } = await load("$lib/EntryView.svelte");
const { default: Transcript } = await load("$lib/Transcript.svelte");
const { default: ValueRow } = await load("$lib/ValueRow.svelte");
const { default: Path } = await load("$lib/Path.svelte");
const { preferences } = await load("$lib/preferences.svelte.ts");

const text = (html) =>
  html.replace(/<!--[^]*?-->/g, "").replace(/<(?:[^>"']|"[^"]*"|'[^']*')*>/g, "");

function fakeMachine(handlers = {}) {
  const notificationListeners = new Set();
  const requestListeners = new Set();
  const openListeners = new Set();
  return {
    id: "m-perf",
    label: "Perf Box",
    connection: "open",
    onNotification(fn) {
      notificationListeners.add(fn);
      return () => notificationListeners.delete(fn);
    },
    onServerRequest(fn) {
      requestListeners.add(fn);
      return () => requestListeners.delete(fn);
    },
    retireThreadPrompts() {},
    onOpen(fn) {
      openListeners.add(fn);
      return () => openListeners.delete(fn);
    },
    async request(method, params, options) {
      if (handlers[method]) return handlers[method](params, options);
      if (method === "hooks/list") return { bypassHookTrust: false, data: [] };
      return {};
    },
    async resource() {
      return {};
    },
    emitNotification(n) {
      for (const fn of notificationListeners) fn(n);
    },
    emitServerRequest(r) {
      for (const fn of requestListeners) fn(r);
    },
  };
}

test("a blocked stop stays before the retry when refreshed history omits live hooks", async () => {
  const thread = { id: "thread", cwd: "/repo", status: { type: "active", activeFlags: [] } };
  const first = { type: "agentMessage", id: "first", phase: "final_answer", text: "Initial reply" };
  const retry = { ...first, id: "retry", text: "Cleanup complete" };
  const prior = {
    type: "hookRun",
    id: "prior",
    run: { id: "check", eventName: "preToolUse", status: "completed", entries: [] },
  };
  const turn = {
    id: "turn",
    status: "inProgress",
    items: [prior, first, { ...prior, id: "second-check" }],
  };
  const machine = fakeMachine({
    "thread/resume": () => ({ thread, model: "fixture", initialTurnsPage: { data: [turn] } }),
  });
  const stream = new Stream();
  stream.connect(thread.id, machine);
  await stream.refresh();
  const emit = (method, params) =>
    machine.emitNotification({
      method,
      params: { threadId: thread.id, turnId: turn.id, ...params },
    });
  const run = { id: "gate", eventName: "stop", entries: [], status: "blocked", startedAt: 1 };
  emit("hook/started", { run: { ...run, status: "running" } });
  emit("hook/completed", { run });
  emit("item/completed", { item: retry });
  emit("hook/completed", { run: { ...run, startedAt: 2, status: "completed" } });
  const rows = () => stream.transcriptEntries.map((e) => e.values?.[0]?.hook?.status ?? e.itemId);
  assert.deepEqual(rows(), ["completed", "first", "completed", "blocked", "retry", "completed"]);

  turn.items = [first, retry];
  turn.status = "completed";
  await stream.refresh();
  assert.deepEqual(rows(), ["first", "blocked", "retry", "completed"]);
  const html = render(Transcript, { props: { entries: stream.transcriptEntries } }).body;
  assert.match(text(html), /Initial reply[^]*blocked[^]*Cleanup complete/);

  turn.items = [first, { type: "hookRun", id: "saved", run }, retry];
  await stream.refresh();
  assert.deepEqual(rows(), ["first", "blocked", "retry", "completed"]);

  turn.id = "later";
  turn.items = [{ ...retry, id: "later-reply" }];
  await stream.refresh();
  assert.deepEqual(rows(), ["later-reply"]);
});

test("live activity tracks overlapping stop hooks after the final reply", async () => {
  const { default: ThreadActivity } = await load("$lib/ThreadActivity.svelte");
  const thread = { id: "thread", cwd: "/repo", status: { type: "active", activeFlags: [] } };
  const turn = {
    id: "turn",
    status: "inProgress",
    items: [{ type: "agentMessage", id: "reply", phase: "final_answer", text: "Done." }],
  };
  const machine = fakeMachine({
    "thread/resume": () => ({ thread, model: "fixture", initialTurnsPage: { data: [turn] } }),
  });
  const stream = new Stream();
  stream.connect(thread.id, machine);
  await stream.refresh();
  const activity = (asking = false) =>
    text(render(ThreadActivity, { props: { stream, machine, asking, now: Date.now() } }).body);
  const hook = (id, status, turnId = turn.id) =>
    machine.emitNotification({
      method: status === "running" ? "hook/started" : "hook/completed",
      params: { threadId: thread.id, turnId, run: { id, eventName: "stop", status, entries: [] } },
    });

  assert.match(activity(), /Working/);
  hook("first", "running");
  assert.match(activity(), /Hook running/);
  assert.match(activity(true), /Waiting for input/);
  hook("second", "running");
  hook("second", "completed");
  assert.match(activity(), /Hook running/);
  hook("first", "completed");
  assert.match(activity(), /Working/);
  hook("old", "running", "previous");
  assert.match(activity(), /Working/);
  machine.emitNotification({
    method: "turn/completed",
    params: { threadId: thread.id, turn: { ...turn, status: "completed" } },
  });
  assert.equal(activity().trim(), "");
});

test("live activity renders sleeping moon and local wake time during active reminder wait", async () => {
  const { default: ThreadActivity } = await load("$lib/ThreadActivity.svelte");
  const wakeAt = Math.floor(Date.now() / 1000) + 3600;
  const thread = {
    id: "sleep-thread",
    cwd: "/repo",
    status: { type: "active", activeFlags: ["waitingOnReminder"] },
  };
  const turn = {
    id: "turn",
    status: "inProgress",
    startedAt: Math.floor(Date.now() / 1000) - 45,
    items: [],
  };
  const machine = fakeMachine({
    "thread/resume": () => ({ thread, model: "fixture", initialTurnsPage: { data: [turn] } }),
  });
  const stream = new Stream();
  stream.connect(thread.id, machine);
  await stream.refresh();
  machine.emitNotification({
    method: "thread/activity/updated",
    params: { rootThreadId: thread.id, threadId: thread.id, activity: "Wait one hour for UI test" },
  });
  const renderBar = () =>
    render(ThreadActivity, { props: { stream, machine, asking: false, now: Date.now(), wakeAt } })
      .body;

  const sleepingHtml = renderBar();
  assert.match(text(sleepingHtml), /Sleeping until /);
  assert.doesNotMatch(text(sleepingHtml), /Wait one hour for UI test/);
  assert.doesNotMatch(text(sleepingHtml), /45s/);
  assert.match(sleepingHtml, /lucide-moon-star/);

  machine.emitNotification({
    method: "thread/status/changed",
    params: { threadId: thread.id, status: { type: "active", activeFlags: [] } },
  });
  const activeHtml = renderBar();
  assert.match(text(activeHtml), /Wait one hour for UI test/);
  assert.doesNotMatch(activeHtml, /lucide-moon-star/);
});

test("streaming deltas notify only the live row, not settled rows or structural grouping", async () => {
  const settledItems = Array.from({ length: 40 }, (_, i) => ({
    id: `msg-${i}`,
    type: "agentMessage",
    text: `Settled message ${i}`,
    phase: "commentary",
  }));
  const thread = {
    id: "thread-perf",
    cwd: "/repo",
    status: { type: "idle" },
    turns: [],
  };
  const machine = fakeMachine({
    "thread/resume": () => ({
      thread,
      model: "fixture",
      initialTurnsPage: {
        data: [{ id: "t1", status: "completed", items: settledItems }],
      },
    }),
  });

  const stream = new Stream();
  stream.connect(thread.id, machine);
  await stream.refresh();

  // Start a live turn with an empty reasoning item and a live agentMessage.
  machine.emitNotification({
    method: "turn/started",
    params: { threadId: thread.id, turn: { id: "t2", status: "inProgress", items: [] } },
  });
  machine.emitNotification({
    method: "item/started",
    params: {
      threadId: thread.id,
      turnId: "t2",
      item: { id: "reason-live", type: "reasoning", summary: [], content: [] },
    },
  });
  machine.emitNotification({
    method: "item/started",
    params: {
      threadId: thread.id,
      turnId: "t2",
      item: { id: "msg-live", type: "agentMessage", text: "", phase: "final" },
    },
  });

  const settledEntries = stream.transcriptEntries.slice(0, 40);
  const reasonSeed = stream.transcriptEntries.find((e) => e.itemId === "reason-live");
  const liveSeed = stream.transcriptEntries.find((e) => e.itemId === "msg-live");
  assert.ok(reasonSeed && liveSeed);

  let structuralRuns = 0;
  let settledRuns = 0;
  let liveRuns = 0;
  let reasonVisibilityRuns = 0;

  const structuralDerived = trackDerived(() => {
    let count = 0;
    for (const entry of stream.transcriptEntries) {
      if (entry.kind === "reasoning" && !stream.hasReasoningContent(entry)) continue;
      stream.structuralEntry(entry);
      count++;
    }
    return count;
  });

  const observer = await observeEffects([
    () => {
      structuralRuns++;
      void structuralDerived.read();
    },
    () => {
      settledRuns++;
      stream.entry(settledEntries[0].seq);
      stream.entry(settledEntries[20].seq);
      stream.entry(settledEntries[39].seq);
    },
    () => {
      liveRuns++;
      stream.entry(liveSeed.seq);
    },
    () => {
      reasonVisibilityRuns++;
      stream.hasReasoningContent(reasonSeed);
    },
  ]);

  try {
    structuralRuns = 0;
    settledRuns = 0;
    liveRuns = 0;
    reasonVisibilityRuns = 0;
    const derivedRunsBefore = structuralDerived.runs;

    // 25 streaming text deltas on the live agentMessage.
    for (let i = 0; i < 25; i++) {
      machine.emitNotification({
        method: "item/agentMessage/delta",
        params: { threadId: thread.id, turnId: "t2", itemId: "msg-live", delta: ` tok${i}` },
      });
      await observer.flush();
    }
    assert.equal(liveRuns, 25, "live row tracks every delta");
    assert.equal(settledRuns, 0, "settled rows must not wake on another row's deltas");
    assert.equal(structuralRuns, 0, "structural grouping must not rerun on text deltas");
    assert.equal(
      structuralDerived.runs,
      derivedRunsBefore,
      "structural $derived must not recompute on text deltas",
    );

    // 10 streaming summary deltas on an initially-empty running reasoning item.
    for (let i = 0; i < 10; i++) {
      machine.emitNotification({
        method: "item/reasoning/summaryTextDelta",
        params: {
          threadId: thread.id,
          turnId: "t2",
          itemId: "reason-live",
          summaryIndex: 0,
          delta: ` step${i}`,
        },
      });
      await observer.flush();
    }
    assert.equal(
      reasonVisibilityRuns,
      1,
      "empty running reasoning transitions visibility at most once",
    );
    assert.equal(
      structuralRuns,
      1,
      "structural grouping reruns once on empty -> non-empty reasoning, not on subsequent deltas",
    );
    assert.equal(
      structuralDerived.runs,
      derivedRunsBefore + 1,
      "structural $derived recomputes once on empty -> non-empty reasoning",
    );
    assert.equal(settledRuns, 0, "settled rows remain untouched across reasoning deltas");

    // Structural rebuild on item/completed keeps object identity for unchanged settled entries.
    const beforeRefs = stream.transcriptEntries.slice(0, 40);
    machine.emitNotification({
      method: "item/completed",
      params: {
        threadId: thread.id,
        turnId: "t2",
        item: { id: "msg-live", type: "agentMessage", text: "done", phase: "final" },
      },
    });
    await observer.flush();
    const afterRefs = stream.transcriptEntries.slice(0, 40);
    for (let i = 0; i < beforeRefs.length; i++) {
      assert.equal(afterRefs[i], beforeRefs[i], `unchanged entry ${i} preserves reference`);
    }
  } finally {
    observer.dispose();
    structuralDerived.dispose();
    await stream.close();
  }
});

test("settled edit runs over 10 files fold inline and defer hidden rows until opened", () => {
  const values = Array.from({ length: 35 }, (_, i) => ({
    kind: "op",
    verb: "Edit",
    path: `src/file-${i}.ts`,
    label: "+1 −0",
    effect: true,
  }));
  const html = render(EntryView, {
    props: {
      entry: {
        seq: 1,
        kind: "tool",
        content: { turnId: "t1", itemId: "cmd-1" },
        values: [{ kind: "op", verb: "Ran", code: "apply-batch" }, ...values],
      },
      owner: "/root",
    },
  }).body;

  assert.match(html, /src\/file-0\.ts/);
  assert.match(html, /src\/file-9\.ts/);
  assert.match(html, /25 more files/);
  assert.doesNotMatch(html, /src\/file-10\.ts/);
  assert.doesNotMatch(html, /src\/file-34\.ts/);
});

test("collapsed activity group mounts zero inner entry rows until opened", () => {
  const previous = preferences.tools;
  try {
    preferences.tools = "auto";
    const entries = Array.from({ length: 15 }, (_, i) => ({
      seq: i + 1,
      position: i + 1,
      turnId: "t1",
      itemId: `read-${i}`,
      agent: "/root",
      kind: "tool",
      values: [{ kind: "op", verb: "Read", code: `pkg/file-${i}.go`, exitCode: 0 }],
    }));
    const html = render(Transcript, { props: { entries } }).body;
    assert.match(html, /15 read steps/);
    assert.equal((html.match(/data-entry="/g) ?? []).length, 0);
    assert.doesNotMatch(text(html), /pkg\/file-0\.go/);

    preferences.tools = "expanded";
    const expanded = render(Transcript, { props: { entries } }).body;
    assert.equal((expanded.match(/data-entry="/g) ?? []).length, 15);
    assert.match(text(expanded), /pkg\/file-0\.go/);
  } finally {
    preferences.tools = previous;
  }
});

test("ValueRow mounts output disclosure controls only when output is collapsible", () => {
  const plain = render(ValueRow, {
    props: {
      value: { kind: "op", verb: "Read", path: "src/main.ts", label: "L1-L10" },
    },
  }).body;
  assert.match(plain, /data-ai-element="tool"/);
  assert.doesNotMatch(plain, /aria-label="Output:|data-slot="trace-collapsible"/);

  const disclosed = render(ValueRow, {
    props: {
      value: {
        kind: "op",
        verb: "Ran",
        code: "seq 1 20",
        exitCode: 0,
        tail: Array.from({ length: 12 }, (_, i) => `line ${i + 1}`),
      },
    },
  }).body;
  assert.match(disclosed, /aria-label="Output: 12 lines"/);
  assert.match(disclosed, /data-slot="trace-collapsible"/);
});

test("Path avoids HTML dir attributes that trigger Svelte template dir churn", () => {
  const html = render(Path, { props: { path: "src/lib/Transcript.svelte" } }).body;
  assert.doesNotMatch(html, /\bdir="(?:rtl|ltr)"/);
  assert.match(html, /<bdi[^>]*>src\/lib\/Transcript\.svelte<\/bdi>/);
});

test("highlight skips async observation for plain text, empty, and oversized blocks", () => {
  assert.equal(needsAsyncHighlight("", "ts"), false);
  assert.equal(needsAsyncHighlight("plain log output", undefined), false);
  assert.equal(needsAsyncHighlight("x".repeat(70_000), "ts"), false);
  assert.equal(needsAsyncHighlight("const x = 1;", "ts"), true);
  assert.match(cachedHighlight("M\t3\t1\tsrc/app.css", undefined) ?? "", /\+3/);
});

test("AcpStreamAdapter.entry resolves by seq in O(1) via indexed map", () => {
  let projection = createAcpProjectionState();
  for (let i = 0; i < 30; i++) {
    projection = appendAcpUserMessage(projection, `Prompt ${i}`);
  }
  const adapter = new AcpStreamAdapter(
    { id: "m1", label: "Box", connection: "open" },
    "agy",
    "sess-1",
    { projection },
  );
  const all = adapter.transcriptEntries;
  assert.equal(all.length, 30);
  const last = all.at(-1);
  assert.equal(adapter.entry(last.seq), last);
  assert.equal(adapter.entry(999_999), undefined);
});
