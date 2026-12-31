import assert from "node:assert/strict";
import { test } from "node:test";

const storage = new Map();
globalThis.localStorage = {
  get length() {
    return storage.size;
  },
  key: (index) => [...storage.keys()][index] ?? null,
  getItem: (key) => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, String(value)),
  removeItem: (key) => storage.delete(key),
};
globalThis.location = { hash: "", pathname: "/", search: "" };
globalThis.history = { pushState: () => {}, replaceState: () => {} };
globalThis.addEventListener = () => {};

const {
  ThreadControl,
  questionAnswers,
  questionDraft,
  serverRequestToPrompt,
  skillsAfterEdit,
  toNativeUserInput,
} = await import("./semantic.svelte.ts");
const {
  PERSISTENT_EFFORT,
  formatEffortLabel,
  persistentModels,
  resolveEffortAfterPersistent,
  resolveSideChatEffortAfterPersistent,
  supportsPersistent,
} = await import("./persistent.ts");
const { Stream, ThreadStreams, itemToEntry, streams } = await import("./stream.svelte.ts");
const { formatPathReference, prepareAttachments, submissionAttachments, textUploadSnapshot } =
  await import("./attachments.ts");
const { SideAnswer } = await import("./side-answer.svelte.ts");
const { TransportError } = await import("./transport.ts");

function fakeMachine(handlers = {}) {
  const notificationListeners = new Set();
  const requestListeners = new Set();
  const openListeners = new Set();
  const requests = [];
  const responses = [];
  const errorResponses = [];
  return {
    id: "m1",
    label: "Test Box",
    connection: "open",
    requests,
    responses,
    errorResponses,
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
      requests.push({ method, params });
      if (handlers[method]) return handlers[method](params, options);
      if (method === "hooks/list") return { bypassHookTrust: false, data: [] };
      return {};
    },
    async resource(kind, params) {
      requests.push({ kind, params });
      if (handlers[kind]) return handlers[kind](params);
      return {};
    },
    respond(id, result) {
      responses.push({ id, result });
    },
    respondError(id, code, message) {
      errorResponses.push({ id, code, message });
    },
    emitNotification(n) {
      for (const fn of notificationListeners) fn(n);
    },
    emitOpen() {
      for (const fn of openListeners) fn();
    },
    emitServerRequest(r) {
      for (const fn of requestListeners) fn(r);
    },
  };
}

test("Away follows native family updates, not the displayed child", async () => {
  const state = { familyId: "family", rootThreadId: "root", enabled: true, revision: 1 };
  const control = new ThreadControl();
  const machine = fakeMachine({
    "thread/awayMode": () => ({ state }),
  });
  control.connect("child", machine, "root");
  await Promise.resolve();
  assert.equal(control.away, true);
  assert.equal(await control.sendInput("/away", []), undefined);
  assert.deepEqual(
    machine.requests.filter(({ method }) => method === "thread/awayMode"),
    [
      { method: "thread/awayMode", params: { threadId: "child", action: "read" } },
      { method: "thread/awayMode", params: { threadId: "child", action: "toggle" } },
    ],
  );
  const notify = (next) =>
    machine.emitNotification({
      method: "thread/awayMode/changed",
      params: { state: { ...state, ...next } },
    });
  notify({ familyId: "other", rootThreadId: "other", enabled: false, revision: 3 });
  assert.equal(control.away, true);
  notify({ enabled: false, revision: 2 });
  notify({});
  assert.equal(control.away, false);
  state.enabled = true;
  state.revision = 3;
  machine.emitOpen();
  await Promise.resolve();
  assert.equal(control.away, true);
  control.release();
  assert.equal(control.away, false);
});

test("closing a thread drops its pending hook inventory", async () => {
  const inventory = Promise.withResolvers();
  const machine = fakeMachine({ "hooks/list": () => inventory.promise });
  const control = new ThreadControl();
  control.connect("root", machine);
  const review = control.reviewHooks(true);
  machine.emitNotification({ method: "thread/closed", params: { threadId: "root" } });
  inventory.resolve({
    data: [
      {
        hooks: [
          { key: "late", currentHash: "old", trustStatus: "untrusted", sourcePath: "/hooks.json" },
        ],
      },
    ],
  });
  await review;
  assert.deepEqual(control.prompts.approvals, []);
  assert.equal(control.awaitingHookReview, false);
  control.release();
});

test("hook review blocks first input, declines by default, and retries exact trust", async () => {
  const record = {
    handlerType: "command",
    command: "printf reviewed",
    sourcePath: "/repo/.codex/hooks.json",
    eventName: "sessionStart",
    enabled: true,
  };
  let failSave = true;
  const machine = fakeMachine({
    "hooks/list": ({ threadId }) => ({
      bypassHookTrust: threadId === "bypass",
      data: [
        {
          cwd: "/repo",
          hooks: [
            { ...record, key: "untouched", currentHash: "old", trustStatus: "trusted" },
            { ...record, key: "decline", currentHash: "one", trustStatus: "untrusted" },
            {
              ...record,
              key: "modified.key",
              currentHash: "decl/content",
              trustStatus: "modified",
            },
          ],
        },
      ],
    }),
    "hooks/trust": () => {
      if (failSave) throw new TransportError("store unavailable", "refused");
      return {};
    },
  });
  const control = new ThreadControl();
  control.connect("root", machine);
  assert.match(await control.sendInput("first message", []), /review hook trust/i);
  await control.reviewHooks(true);
  await control.reviewHooks(true);
  const [first, second] = control.prompts.approvals;
  assert.equal(control.prompts.approvals.length, 2);
  assert.equal(first.details[1], "Source: .codex/hooks.json");
  assert.equal(first.choices[0].label, "Continue without trusting");
  assert.match(await control.decideApproval(second, 1), /no longer available/);
  assert.match(await control.decideApproval(first, 2), /choice is no longer available/);
  assert.equal(await control.decideApproval(first, 0), undefined);
  assert.equal(
    machine.requests.some(({ method }) => method === "hooks/trust"),
    false,
  );
  assert.match(await control.decideApproval(second, 1), /store unavailable/);
  assert.equal(control.prompts.approvals[0], second);
  assert.equal(control.awaitingHookReview, true);
  failSave = false;
  assert.equal(await control.decideApproval(second, 1), undefined);
  assert.equal(control.awaitingHookReview, false);
  assert.deepEqual(
    machine.requests.filter(({ method }) => method === "hooks/trust").map(({ params }) => params),
    Array.from({ length: 2 }, () => ({
      threadId: "root",
      key: "modified.key",
      currentHash: "decl/content",
    })),
  );
  control.connect("bypass", machine);
  await control.reviewHooks(true);
  assert.deepEqual(control.prompts.approvals, []);
  assert.equal(control.awaitingHookReview, false);
  assert.deepEqual(
    machine.requests.filter(({ method }) => method === "hooks/list").map(({ params }) => params),
    [{ threadId: "root" }, { threadId: "bypass" }],
  );
  control.release();
});

function resumedThread(id, initialTurnsPage) {
  return { thread: { id, cwd: "/repo", status: { type: "idle" }, turns: [] }, initialTurnsPage };
}

function transcriptTurnPage(last, first, nextCursor) {
  return {
    nextCursor,
    data: Array.from({ length: last - first + 1 }, (_, index) => {
      const n = last - index;
      return {
        id: `t${n}`,
        status: n === 37 ? "inProgress" : "completed",
        items: [{ id: `m${n}`, type: "agentMessage", text: `turn ${n}` }],
      };
    }),
  };
}

test("toNativeUserInput converts text and attachments to native UserInput items", () => {
  const input = toNativeUserInput("Hello", [
    { source: "path", path: "docs/diagram.png" },
    { source: "path", path: "docs/release notes.md", fileReference: true },
    { source: "upload", name: "shot.png", data: "data:image/png;base64,AA==" },
    { source: "upload", name: "clip.png", mime: "image/png", data: "iVBORw==" },
    { source: "upload", name: "photo.jpg", data: "/9j/4A==" },
  ]);
  assert.deepEqual(input, [
    { type: "text", text: "Hello", text_elements: [] },
    { type: "localImage", path: "docs/diagram.png" },
    { type: "text", text: "@'docs/release notes.md'", text_elements: [] },
    { type: "image", url: "data:image/png;base64,AA==" },
    { type: "image", url: "data:image/png;base64,iVBORw==" },
    { type: "image", url: "data:image/jpeg;base64,/9j/4A==" },
  ]);
});

test("attachment placeholders are byte-scoped in the input without repeating a file mention", () => {
  const mention = "@'notes.md'";
  const image = "[Image photo.png]";
  const text = `猫 ${mention} ${image}`;
  assert.deepEqual(
    toNativeUserInput(text, [
      { source: "path", path: "photo.png", placeholder: image },
      { source: "path", path: "notes.md", fileReference: true, placeholder: mention },
    ]),
    [
      {
        type: "text",
        text,
        text_elements: [
          { byteRange: { start: 4, end: 15 }, placeholder: mention },
          { byteRange: { start: 16, end: 33 }, placeholder: image },
        ],
      },
      { type: "localImage", path: "photo.png" },
    ],
  );
});

test("selected text reaches the model but live and saved messages show only its marker", () => {
  const text = "猫 [Selected dialog 2]";
  const input = toNativeUserInput(text, [
    {
      source: "selection",
      placeholder: "[Selected dialog 2]",
      name: "dialog",
      path: "src/example.rs",
      data: "日本語\n```",
    },
  ]);
  assert.equal(
    input[1].text,
    "\n\n---\nUser selections:\n- dialog 2 (src/example.rs):\n  ````\n  日本語\n  ```\n  ````",
  );
  for (const content of [input, [{ ...input[0], text: text + input[1].text }]]) {
    const entry = itemToEntry({ type: "userMessage", id: "u", content }, 1, 1, "turn");
    assert.equal(entry.text, text);
    assert.deepEqual(entry.spans, [{ Start: 4, End: 23, Kind: 2 }]);
  }
});

test("formatPathReference and itemToEntry project spilledPath compactly with explicit tokens", () => {
  assert.equal(
    formatPathReference("/tmp/mekugi-session-thr/user_messages/msg-deadbeef"),
    "@/tmp/mekugi-session-thr/user_messages/msg-deadbeef",
  );
  assert.equal(
    formatPathReference("/tmp/dir with space/user_messages/msg-1"),
    "@'/tmp/dir with space/user_messages/msg-1'",
  );
  assert.equal(formatPathReference("/tmp/a'b/msg-1"), '@"/tmp/a\'b/msg-1"');
  assert.equal(formatPathReference("/tmp/msg."), "@'/tmp/msg.'");

  const spilledPath = "/tmp/dir with space/user_messages/msg-deadbeef";
  const wantSpill = formatPathReference(spilledPath);
  const bodyPrefix = "Inspect @main.go with $review and [Selected diff] plus [Image shot.png]: ";
  const body = bodyPrefix + "x".repeat(300);
  const encoder = new TextEncoder();
  const byteSpan = (needle) => {
    const start = encoder.encode(body.slice(0, body.indexOf(needle))).length;
    return {
      byteRange: { start, end: start + encoder.encode(needle).length },
      placeholder: needle,
    };
  };
  const spilledItem = {
    type: "userMessage",
    id: "u-spilled",
    spilledPath,
    content: [
      {
        type: "text",
        text: body,
        text_elements: [
          byteSpan("@main.go"),
          byteSpan("$review"),
          byteSpan("[Selected diff]"),
          byteSpan("[Image shot.png]"),
        ],
      },
      { type: "text", text: "\n\n---\nUser selections:\n- diff:\n  ```\n  +ok\n  ```" },
      { type: "text", text: "@'notes.md'#L1-L3,L10", text_elements: [] },
      { type: "skill", name: "review", path: "/ws/SKILL.md" },
      { type: "mention", name: "docs.md", path: "/ws/docs.md" },
      { type: "localImage", path: "/ws/shot.png" },
      { type: "image", url: "data:image/png;base64,AA==" },
    ],
  };
  const entry = itemToEntry(spilledItem, 1, 1, "turn");
  const wantTokens = [
    [wantSpill, 1],
    ["@main.go", 1],
    ["$review", 1],
    ["[Selected diff]", 2],
    ["[Image shot.png]", 0],
    ["@'notes.md'#L1-L3,L10", 1],
    ["@docs.md", 1],
    ["[Image 2]", 0],
  ];
  assert.equal(entry.text, wantTokens.map(([token]) => token).join(" "));
  let offset = 0;
  const wantSpans = wantTokens.map(([token, Kind], index) => {
    if (index > 0) offset += 1;
    const len = encoder.encode(token).length;
    const span = { Start: offset, End: offset + len, Kind };
    offset += len;
    return span;
  });
  assert.deepEqual(entry.spans, wantSpans);
  assert.ok(entry.spilled, "expected spilled preview metadata");
  assert.ok(entry.spilled.preview.startsWith("Inspect @main.go"));
  assert.ok(entry.spilled.preview.endsWith("…"));
  assert.equal([...entry.spilled.preview].length, 121);
  assert.match(entry.spilled.meta, /B · \d+ lines$/);
  const rewindEntry = itemToEntry({ ...spilledItem, spilledPath: null }, 0, 0, "turn");
  assert.ok(rewindEntry.text.startsWith(bodyPrefix));
  assert.equal(rewindEntry.spilled, undefined);
});

test("re-enabling predictions ignores the previous reply for the same turn", async () => {
  storage.clear();
  const replies = [];
  const machine = fakeMachine({
    "thread/prediction/request": (_params, options) => {
      const reply = Promise.withResolvers();
      replies.push({ reply, signal: options?.signal });
      return reply.promise;
    },
  });
  const control = new ThreadControl();
  assert.equal(control.predictionsEnabled, true);
  control.connect("main", machine);
  const completed = {
    method: "turn/completed",
    params: { threadId: "main", turn: { id: "turn", status: "completed" } },
  };
  machine.emitNotification(completed);
  control.setPredictions(false);
  assert.equal(storage.get("mekugi.predictions"), "false");
  assert.equal(replies[0].signal?.aborted, true);
  control.setPredictions(true);
  assert.equal(storage.get("mekugi.predictions"), "true");
  machine.emitNotification(completed);
  assert.equal(replies.length, 2);
  assert.deepEqual(
    machine.requests.filter((r) => r.method === "thread/prediction/request")[0].params,
    { threadId: "main", sourceTurnId: "turn", automatic: true, trigger: "live" },
  );
  replies[1].reply.resolve({ text: "Current suggestion" });
  replies[0].reply.resolve({ text: "Stale suggestion" });
  await new Promise(setImmediate);
  assert.equal(control.prediction, "Current suggestion");
  control.release();
});

test("catch-up prediction sets automatic/trigger, persists off state, and aborts on turn start or release", async () => {
  storage.clear();
  const signals = [];
  const machine = fakeMachine({
    "thread/prediction/request": (_params, options) => {
      signals.push(options?.signal);
      return new Promise(() => {});
    },
  });
  const control = new ThreadControl();
  control.connect("main", machine);
  control.requestCatchUpPrediction("turn-idle", 0);
  const predCalls = machine.requests.filter((r) => r.method === "thread/prediction/request");
  assert.equal(predCalls.length, 1);
  assert.deepEqual(predCalls[0].params, {
    threadId: "main",
    sourceTurnId: "turn-idle",
    automatic: true,
    trigger: "catch_up",
  });
  assert.equal(signals[0]?.aborted, false);
  machine.emitNotification({
    method: "turn/started",
    params: { threadId: "main", turn: { id: "turn-2", status: "inProgress" } },
  });
  assert.equal(signals[0]?.aborted, true);
  control.requestCatchUpPrediction("turn-2", 0);
  assert.equal(signals[1]?.aborted, false);
  control.release();
  assert.equal(signals[1]?.aborted, true);
  storage.set("mekugi.predictions", "false");
  assert.equal(new ThreadControl().predictionsEnabled, false);
  storage.clear();
});

test("predictions survive failed sends and clear on successful send or archive", async () => {
  storage.clear();
  let failNext = true;
  const machine = fakeMachine({
    "thread/prediction/request": () => ({ text: "Run the tests" }),
    "turn/start": () => {
      if (failNext) {
        failNext = false;
        return Promise.reject(new Error("temporary failure"));
      }
      return { turn: { id: "turn-2", status: "inProgress" } };
    },
    "thread/shellCommand": () => ({}),
  });
  const control = new ThreadControl();
  control.connect("main", machine);
  await control.reviewHooks(true);
  control.setPredictions(true);
  machine.emitNotification({
    method: "turn/completed",
    params: { threadId: "main", turn: { id: "turn-1", status: "completed" } },
  });
  await new Promise(setImmediate);
  assert.equal(control.prediction, "Run the tests");

  // A failed send does not discard the prediction.
  const failed = await control.sendInput("hello");
  assert.ok(failed);
  assert.equal(control.prediction, "Run the tests");

  // A successful send clears the prediction immediately, even before turn/started.
  const sent = await control.sendInput("hello");
  assert.equal(sent, undefined);
  assert.equal(control.prediction, undefined);

  // A successful shell command also clears the prediction.
  machine.emitNotification({
    method: "turn/completed",
    params: { threadId: "main", turn: { id: "turn-2", status: "completed" } },
  });
  await new Promise(setImmediate);
  assert.equal(control.prediction, "Run the tests");
  const shellSent = await control.sendInput("!ls");
  assert.equal(shellSent, undefined);
  assert.equal(control.prediction, undefined);

  // Archiving the thread clears the prediction.
  machine.emitNotification({
    method: "turn/completed",
    params: { threadId: "main", turn: { id: "turn-3", status: "completed" } },
  });
  await new Promise(setImmediate);
  assert.equal(control.prediction, "Run the tests");
  machine.emitNotification({
    method: "thread/archived",
    params: { threadId: "main" },
  });
  assert.equal(control.prediction, undefined);
  control.release();
});

function countChangedEntries(before, after) {
  return before.reduce((acc, entry, idx) => acc + (entry === after[idx] ? 0 : 1), 0);
}

async function measureSingleDeltaRegenerations(historyCount) {
  const historyTurns = Array.from({ length: historyCount }, (_, idx) => ({
    id: `hist-${idx}`,
    rootTurnId: null,
    items: [
      {
        type: "agentMessage",
        id: `hist-msg-${idx}`,
        text: `History ${idx}`,
        moderation: null,
        phase: null,
        memoryCitation: null,
        delivery: null,
        questions: null,
      },
    ],
    itemsView: "full",
    status: "completed",
    error: null,
    startedAt: null,
    completedAt: null,
    durationMs: null,
  }));
  const liveTurn = {
    id: "turn-live",
    rootTurnId: null,
    items: [
      {
        type: "agentMessage",
        id: "live-msg",
        text: "Hel",
        moderation: null,
        phase: null,
        memoryCitation: null,
        delivery: null,
        questions: null,
      },
      {
        type: "commandExecution",
        id: "live-cmd",
        command: "echo hi",
        cwd: "/repo",
        processId: null,
        status: "inProgress",
        commandActions: [],
        aggregatedOutput: "out1\n",
        exitCode: null,
        durationMs: null,
      },
    ],
    itemsView: "full",
    status: "inProgress",
    error: null,
    startedAt: null,
    completedAt: null,
    durationMs: null,
  };
  const olderTurn = {
    id: "hist-older",
    rootTurnId: null,
    items: [
      {
        type: "agentMessage",
        id: "hist-older-msg",
        text: "Earlier history",
        moderation: null,
        phase: null,
        memoryCitation: null,
        delivery: null,
        questions: null,
      },
    ],
    itemsView: "full",
    status: "completed",
    error: null,
    startedAt: null,
    completedAt: null,
    durationMs: null,
  };
  const machine = fakeMachine({
    "thread/resume": () => ({
      thread: {
        id: "t-delta",
        cwd: "/repo",
        status: { type: "active", activeFlags: [] },
        turns: [],
      },
      initialTurnsPage: {
        data: [liveTurn, ...historyTurns.toReversed()],
        nextCursor: "older-cursor",
      },
    }),
    "thread/turns/list": () => ({ data: [olderTurn], nextCursor: null }),
    "thread/subtree/list": () => ({ data: [] }),
  });
  const s = new Stream();
  s.connect("t-delta", machine);
  await new Promise(setImmediate);

  const snapshotEntries = () => s.main.order.map((seq) => s.entry(seq));

  const feedBefore = s.main;
  const beforeText = snapshotEntries();
  machine.emitNotification({
    method: "item/agentMessage/delta",
    params: { threadId: "t-delta", turnId: "turn-live", itemId: "live-msg", delta: "lo" },
  });
  const afterText = snapshotEntries();
  assert.equal(s.main, feedBefore);
  const textRegenerated = countChangedEntries(beforeText, afterText);
  assert.equal(textRegenerated, 1);

  const beforeCmd = snapshotEntries();
  machine.emitNotification({
    method: "item/commandExecution/outputDelta",
    params: { threadId: "t-delta", turnId: "turn-live", itemId: "live-cmd", delta: "out2\n" },
  });
  const afterCmd = snapshotEntries();
  assert.equal(s.main, feedBefore);
  assert.equal(countChangedEntries(beforeCmd, afterCmd), 1);

  // Load older turns and verify subsequent deltas still update only the affected entry in place.
  assert.equal(await s.earlier(), true);
  const feedAfterEarlier = s.main;
  const beforeAfterEarlier = snapshotEntries();
  machine.emitNotification({
    method: "item/agentMessage/delta",
    params: { threadId: "t-delta", turnId: "turn-live", itemId: "live-msg", delta: "!" },
  });
  const afterAfterEarlier = snapshotEntries();
  assert.equal(s.main, feedAfterEarlier);
  assert.equal(countChangedEntries(beforeAfterEarlier, afterAfterEarlier), 1);

  const liveMsgSeq = s.main.order.at(-2);
  assert.equal(s.entry(liveMsgSeq).text, "Hello!");
  assert.equal(s.activityDetailsItem("turn-live", "live-cmd").aggregatedOutput, "out1\nout2\n");
  s.close();
  return textRegenerated;
}

test("streamed text and command deltas update only the affected entry across loaded history", async () => {
  const small = await measureSingleDeltaRegenerations(2);
  const large = await measureSingleDeltaRegenerations(40);
  assert.equal(small, 1);
  assert.equal(large, small);
});

test("thread open skips background-terminal lookups for members without processes", async () => {
  const root = {
    id: "root",
    cwd: "/repo",
    status: { type: "idle" },
    extra: { skills: [], backgroundTerminalCount: 0 },
    turns: [],
  };
  const activeWithProc = {
    id: "child-proc",
    parentThreadId: "root",
    cwd: "/repo",
    status: { type: "active", activeFlags: [] },
    extra: { skills: [], backgroundTerminalCount: 1 },
    turns: [],
  };
  const idleEmpty1 = {
    id: "child-idle-1",
    parentThreadId: "root",
    cwd: "/repo",
    status: { type: "idle" },
    extra: { skills: [], backgroundTerminalCount: 0 },
    turns: [],
  };
  const idleEmpty2 = {
    id: "child-idle-2",
    parentThreadId: "root",
    cwd: "/repo",
    status: { type: "idle" },
    extra: { skills: [], backgroundTerminalCount: 0 },
    turns: [],
  };
  const unloaded1 = {
    id: "child-unloaded-1",
    parentThreadId: "root",
    cwd: "/repo",
    status: { type: "notLoaded" },
    turns: [],
  };
  const unloaded2 = {
    id: "child-unloaded-2",
    parentThreadId: "root",
    cwd: "/repo",
    status: { type: "notLoaded" },
    turns: [],
  };
  const processLists = new Map([
    ["child-proc", [{ processId: "proc-1", turnId: "t1", itemId: "i1", command: "sleep 60" }]],
  ]);
  const machine = fakeMachine({
    "thread/resume": () => ({ thread: root }),
    "thread/subtree/list": () => ({
      data: [root, activeWithProc, idleEmpty1, idleEmpty2, unloaded1, unloaded2],
    }),
    "thread/backgroundTerminals/list": ({ threadId }) => ({
      data: processLists.get(threadId) ?? [],
    }),
  });
  const bgRequests = () =>
    machine.requests
      .filter((req) => req.method === "thread/backgroundTerminals/list")
      .map((req) => req.params.threadId);

  const stream = new Stream();
  stream.connect(root.id, machine);
  await new Promise(setImmediate);
  assert.deepEqual(bgRequests(), ["child-proc"]);
  assert.deepEqual(
    stream.processes.map(({ threadId, processId }) => [threadId, processId]),
    [["child-proc", "proc-1"]],
  );

  // A newly joined member with no background terminals incurs 0 list RPCs.
  machine.emitNotification({
    method: "thread/started",
    params: {
      thread: {
        id: "child-joined",
        parentThreadId: "root",
        cwd: "/repo",
        status: { type: "active", activeFlags: [] },
        extra: { skills: [], backgroundTerminalCount: 0 },
        turns: [],
      },
    },
  });
  await new Promise(setImmediate);
  assert.deepEqual(bgRequests(), ["child-proc"]);

  // When the joined member spawns a background terminal, the change notification loads it.
  processLists.set("child-joined", [
    { processId: "proc-2", turnId: "t2", itemId: "i2", command: "npm run dev" },
  ]);
  machine.emitNotification({
    method: "thread/backgroundTerminals/changed",
    params: { threadId: "child-joined" },
  });
  await new Promise(setImmediate);
  assert.deepEqual(bgRequests(), ["child-proc", "child-joined"]);
  assert.deepEqual(
    stream.processes.map(({ threadId, processId }) => [threadId, processId]),
    [
      ["child-proc", "proc-1"],
      ["child-joined", "proc-2"],
    ],
  );

  // Unloading a member clears its processes without another RPC.
  machine.emitNotification({
    method: "thread/status/changed",
    params: { threadId: "child-proc", status: { type: "notLoaded" } },
  });
  assert.deepEqual(bgRequests(), ["child-proc", "child-joined"]);
  assert.deepEqual(
    stream.processes.map(({ threadId, processId }) => [threadId, processId]),
    [["child-joined", "proc-2"]],
  );
  stream.close();
});

test("queued sendInput supplies clientUserMessageId and refreshQueue reads response.data", async () => {
  const queuedItem = {
    id: "q1",
    input: [{ type: "text", text: "Run tests", text_elements: [] }],
    clientUserMessageId: "c1",
    createdAt: 1700000000,
  };
  const machine = fakeMachine({
    "thread/queue/list": () => ({ data: [queuedItem], nextCursor: null }),
    "thread/queue/add": () => ({ queuedSubmission: queuedItem }),
  });
  const control = new ThreadControl();
  control.connect("t1", machine);
  await control.reviewHooks(true);
  assert.equal(control.queued.length, 1);
  assert.equal(control.queued[0].id, "q1");

  const err = await control.sendInput("Run tests", [], { queue: true });
  assert.equal(err, undefined);
  const addReq = machine.requests.find((r) => r.method === "thread/queue/add");
  assert.ok(addReq);
  assert.equal(addReq.params.threadId, "t1");
  assert.equal(typeof addReq.params.clientUserMessageId, "string");
  assert.ok(addReq.params.clientUserMessageId.length > 0);
  control.release();
});

test("browser shell drafts execute immediately or queue without model input", async () => {
  const machine = fakeMachine();
  const control = new ThreadControl();
  control.connect("t1", machine);
  await control.reviewHooks(true);

  assert.equal(await control.sendInput("!printf '%s' x "), undefined);
  assert.equal(await control.sendInput("!pwd", [], { queue: true }), undefined);
  assert.match(
    await control.sendInput("!pwd", [{ source: "path", path: "/repo/diagram.png" }]),
    /attachments/,
  );
  assert.ok(
    !machine.requests.some(({ method }) => method === "turn/start" || method === "turn/steer"),
  );
  assert.deepEqual(
    machine.requests.filter(({ method }) => method.endsWith("/shellCommand")),
    [
      { method: "thread/shellCommand", params: { threadId: "t1", command: "printf '%s' x" } },
      { method: "thread/queue/shellCommand", params: { threadId: "t1", command: "pwd" } },
    ],
  );
  control.release();
});

test("reasoning projection retains only public summary sections", () => {
  const item = {
    type: "reasoning",
    id: "r1",
    summary: ["**Public**\n\nFirst", "Second"],
    content: ["Raw content"],
  };
  assert.deepEqual(itemToEntry(item, 6, 1, "turn", "/root", true).values, [
    { kind: "reasoning", label: "Public", body: "**Public**\n\nFirst", live: false },
    { kind: "reasoning", label: "Second", body: "Second", live: true },
  ]);
  assert.deepEqual(itemToEntry({ ...item, summary: [] }, 6, 1, "turn").values, []);
});

test("editing waiting browser messages uses the native originals and leaves shell entries alone", async () => {
  const original = {
    id: "queued-id",
    kind: "message",
    input: [
      {
        type: "text",
        text: "[Image map.png]",
        text_elements: [{ placeholder: "[Image map.png]", byteRange: { start: 0, end: 15 } }],
      },
      { type: "image", url: "data:image/png;base64,AA==" },
    ],
    clientUserMessageId: "original-id",
    responsesapiClientMetadata: { client_type: "web" },
  };
  const shell = { id: "shell-id", kind: "shellCommand", input: [{ type: "text", text: "!pwd" }] };
  const other = { ...original, id: "other", clientUserMessageId: "other-id" };
  let waiting = [original, shell, other];
  const machine = fakeMachine({
    "thread/queue/list": () => ({ data: waiting, nextCursor: null }),
    "turn/steer": () => {
      throw new Error("The active turn changed.");
    },
    "thread/queue/take": () => {
      waiting = [shell, other];
      return { data: [original] };
    },
  });
  const control = new ThreadControl();
  control.connect("t1", machine);
  await control.reviewHooks(true);
  await control.steerWaiting(original.id, "active-turn");
  assert.deepEqual(
    machine.requests.filter((r) => ["turn/steer", "thread/queue/delete"].includes(r.method)),
    [
      {
        method: "turn/steer",
        params: {
          threadId: "t1",
          expectedTurnId: "active-turn",
          input: original.input,
          clientUserMessageId: original.clientUserMessageId,
          responsesapiClientMetadata: original.responsesapiClientMetadata,
        },
      },
    ],
  );
  await control.editWaiting(original.id);
  assert.deepEqual(machine.requests.find((r) => r.method === "thread/queue/take").params, {
    threadId: "t1",
    queuedSubmissionIds: [original.id],
  });
  const editor = control.editor(machine, "t1");
  assert.equal(editor.text, "[Image map.png]");
  assert.equal(editor.items[0].file.name, "map.png");
  assert.equal(editor.items[0].file.size, 1);
  assert.deepEqual(control.recoveries, []);
  const text = "💡 [Image map.png]";
  const attachments = await prepareAttachments(
    submissionAttachments(text, editor.items),
    new AbortController().signal,
    () => {},
  );
  assert.equal(
    await control.sendInput(text, attachments, { queue: true, restored: editor.restored }),
    undefined,
  );
  assert.deepEqual(machine.requests.find((r) => r.method === "thread/queue/add").params, {
    threadId: "t1",
    clientUserMessageId: original.clientUserMessageId,
    responsesapiClientMetadata: original.responsesapiClientMetadata,
    input: [
      {
        type: "text",
        text: "💡 [Image map.png]",
        text_elements: [{ placeholder: "[Image map.png]", byteRange: { start: 5, end: 20 } }],
      },
      original.input[1],
    ],
  });
  assert.deepEqual(control.recoveries, []);
  assert.deepEqual(control.queued, [shell, other]);
  control.release();
});

test("take keeps selected references, skills and files on the original thread across navigation", async () => {
  const text = "$check [Selected reply] [File hello.txt]";
  const part = {
    type: "text",
    text,
    text_elements: [
      { placeholder: "[Selected reply]", byteRange: { start: 7, end: 23 } },
      { placeholder: "[File hello.txt]", byteRange: { start: 24, end: 40 } },
    ],
  };
  const selection = {
    type: "text",
    text: "\n\n---\nUser selections:\n- reply (main):\n  ```\n  hi\n  ```",
    text_elements: [],
  };
  const file = {
    type: "text",
    text: textUploadSnapshot(
      [{ source: "textUpload", name: "hello.txt", data: "text" }],
      "saved-file",
    ),
    text_elements: [],
  };
  const skill = { type: "skill", name: "check", path: "/project/SKILL.md" };
  const item = {
    id: "taken",
    kind: "message",
    input: [part, selection, file, skill],
    clientUserMessageId: "client",
    responsesapiClientMetadata: null,
  };
  const { promise, resolve } = Promise.withResolvers();
  const machine = fakeMachine({
    "thread/queue/list": () => ({ data: [item] }),
    "thread/queue/take": () => promise,
  });
  const control = new ThreadControl();
  control.connect("original", machine);
  await control.reviewHooks(true);
  const take = control.editWaiting(item.id);
  control.connect("other", machine);
  control.editor(machine, "other").text = "Preserve this";
  resolve({ data: [item] });
  await take;
  assert.equal(control.editor(machine, "other").text, "Preserve this");
  const editor = control.editor(machine, "original");
  assert.equal(editor.text, text);
  assert.deepEqual(editor.skills, [{ name: "check", path: skill.path, start: 0 }]);
  const attachments = await prepareAttachments(
    submissionAttachments(text, editor.items),
    new AbortController().signal,
    () => {},
  );
  assert.deepEqual(
    toNativeUserInput(text, attachments, editor.skills, editor.restored.labels),
    item.input,
  );
  control.release();
});

test("steer and remove only the selected message, including when another row is also waiting", async () => {
  const first = {
    id: "q1",
    kind: "message",
    input: [{ type: "text", text: "one", text_elements: [] }],
    clientUserMessageId: "client1",
  };
  const second = {
    ...first,
    id: "q2",
    input: [{ type: "text", text: "two", text_elements: [] }],
    clientUserMessageId: "client2",
  };
  const machine = fakeMachine({ "thread/queue/list": () => ({ data: [first, second] }) });
  const control = new ThreadControl();
  control.connect("t1", machine);
  await control.reviewHooks(true);
  await control.steerWaiting(second.id, "active");
  assert.deepEqual(
    machine.requests.filter(
      ({ method }) => method === "turn/steer" || method === "thread/queue/delete",
    ),
    [
      {
        method: "turn/steer",
        params: {
          threadId: "t1",
          input: second.input,
          clientUserMessageId: "client2",
          expectedTurnId: "active",
        },
      },
      { method: "thread/queue/delete", params: { threadId: "t1", queuedSubmissionId: "q2" } },
    ],
  );
  control.release();
});

test("a refused browser draft retains the same input and destination for explicit retry", async () => {
  let fail = true;
  const machine = fakeMachine({
    "thread/queue/add": () => {
      if (fail) throw new TransportError("Queue is full", "refused");
      return {};
    },
  });
  const control = new ThreadControl();
  control.connect("original-thread", machine);
  await control.reviewHooks(true);
  let transferred = false;
  assert.equal(
    await control.sendInput("Keep this", [{ source: "upload", name: "a.png", data: "AA==" }], {
      queue: true,
      onRecovery: () => {
        transferred = true;
      },
    }),
    "Queue is full",
  );
  assert.ok(transferred);
  const [recovery] = control.recoveries;
  control.connect("different-thread", machine);
  assert.deepEqual(control.recoveries, []);
  await control.recover(recovery.id, "retry");
  assert.equal(machine.requests.filter((r) => r.method === "thread/queue/add").length, 1);
  control.connect("original-thread", machine);
  fail = false;
  await control.recover(recovery.id, "retry");
  assert.equal(machine.requests.filter((r) => r.method === "thread/queue/add").length, 1);
  await control.reviewHooks(true);
  await control.recover(recovery.id, "retry");
  const [first, retry] = machine.requests.filter((r) => r.method === "thread/queue/add");
  assert.deepEqual(retry, first);
  assert.deepEqual(control.recoveries, []);
  control.release();
});

test("explicit skill choices follow edits and send the chosen catalog paths", async () => {
  const original = "$build and $build";
  const edited = "Please $build and $builder";
  const previous = [
    { start: 0, name: "build", path: "/first/SKILL.md" },
    { start: 11, name: "build", path: "/second/SKILL.md" },
  ];
  const shifted = "Please " + original;
  const skills = skillsAfterEdit(shifted, edited, skillsAfterEdit(original, shifted, previous));
  assert.deepEqual(skills, [{ ...previous[0], start: 7 }]);
  const machine = fakeMachine();
  const control = new ThreadControl();
  control.connect("t1", machine);
  await control.reviewHooks(true);
  assert.equal(await control.sendInput(edited, [], { skills }), undefined);
  const request = machine.requests.find(({ method }) => method === "turn/start");
  assert.deepEqual(request.params.input, [
    { type: "text", text: edited, text_elements: [] },
    { type: "skill", name: "build", path: "/first/SKILL.md" },
  ]);
  const item = { type: "userMessage", id: "u", content: request.params.input };
  assert.equal(itemToEntry(item, 1, 1, "turn").text, edited);
  const standalone = [{ type: "text", text: "Please $builder" }, item.content[1]];
  assert.equal(
    itemToEntry({ ...item, content: standalone }, 1, 1, "turn").text,
    "Please $builder\n$build",
  );
  control.release();
});

test("shellGuard/requestApproval preserves argument boundaries with shell quoting", () => {
  const prompt = serverRequestToPrompt(
    {
      id: 21,
      method: "shellGuard/requestApproval",
      params: {
        threadId: "t1",
        turnId: "turn1",
        startedAtMs: 1000,
        executable: "rm",
        argv: ["-rf", "/tmp/a b", "it's", ""],
        cwd: "/repo",
      },
    },
    "t1",
  );
  assert.equal(prompt?.kind, "approval");
  assert.equal(prompt.approval.subject, "rm -rf '/tmp/a b' 'it'\\''s' ''");
});

test("MCP tool approvals wait for the owning thread and send native elicitation replies", async () => {
  const machine = fakeMachine();
  const control = new ThreadControl();
  control.connect("t1", machine);
  const params = {
    threadId: "t1",
    turnId: null,
    serverName: "work",
    environmentId: null,
    mode: "form",
    message: 'Allow the work MCP server to run tool "update"?',
    requestedSchema: { type: "object", properties: {} },
    _meta: {
      codex_approval_kind: "mcp_tool_call",
      tool_name: "update",
      tool_params: { status: "done" },
    },
  };
  const request = { method: "mcpServer/elicitation/request", id: "8", params };
  machine.emitServerRequest({ ...request, params: { ...params, threadId: "other" } });
  assert.deepEqual(control.prompts.approvals, []);
  machine.emitServerRequest(request);
  assert.deepEqual(machine.errorResponses, []);
  assert.deepEqual(machine.responses, []);
  const [approval] = control.prompts.approvals;
  assert.match(approval.title, /work:update/);
  const { _meta: meta } = params;
  assert.deepEqual(JSON.parse(approval.subject), meta.tool_params);
  assert.deepEqual(
    approval.choices.map((c) => c.decision),
    ["accept", "decline"],
  );
  machine.connection = "disconnected";
  assert.match(await control.decideApproval(approval, 0), /reconnect/);
  assert.deepEqual(machine.responses, []);
  machine.connection = "open";
  machine.emitOpen();
  machine.emitServerRequest({ ...request });
  assert.match(await control.decideApproval(approval, 0), /no longer/);
  assert.equal(await control.decideApproval(control.prompts.approvals[0], 0), undefined);
  machine.emitServerRequest({ ...request, id: 9 });
  assert.equal(await control.decideApproval(control.prompts.approvals[0], 1), undefined);
  machine.emitServerRequest({
    ...request,
    id: 10,
    params: { ...params, _meta: { ...meta, persist: ["session", "always"] } },
  });
  assert.equal(await control.decideApproval(control.prompts.approvals[0], 1), undefined);
  assert.deepEqual(machine.responses, [
    { id: "8", result: { action: "accept", content: null, _meta: null } },
    { id: 9, result: { action: "decline", content: null, _meta: null } },
    { id: 10, result: { action: "accept", content: null, _meta: { persist: "session" } } },
  ]);
  for (const other of [
    { mode: "url" },
    { _meta: null },
    { requestedSchema: { type: "object", properties: { name: { type: "string" } } } },
  ])
    machine.emitServerRequest({ ...request, params: { ...params, ...other } });
  assert.deepEqual(
    machine.errorResponses.map((e) => e.code),
    [-32601, -32601, -32601],
  );
  assert.deepEqual(control.prompts.approvals, []);
  control.release();
});

test("approval without a native session decision remains one-time", async () => {
  const machine = fakeMachine({ "thread/queue/list": () => ({ data: [], nextCursor: null }) });
  const control = new ThreadControl();
  control.connect("t1", machine);

  machine.emitServerRequest({
    id: 10,
    method: "item/commandExecution/requestApproval",
    params: {
      kind: "command",
      threadId: "t1",
      turnId: "turn1",
      itemId: "item1",
      startedAtMs: 1000,
      environmentId: null,
      command: "rm -rf /tmp/foo",
      cwd: "/repo",
    },
  });

  assert.equal(control.prompts.approvals.length, 1);
  const approval = control.prompts.approvals[0];
  assert.deepEqual(
    approval.choices.map((c) => c.decision),
    ["accept", "decline"],
  );

  const err = await control.decideApproval(approval, 0);
  assert.equal(err, undefined);
  assert.deepEqual(machine.responses, [{ id: 10, result: { decision: "accept" } }]);
  assert.equal(control.prompts.approvals.length, 0);
  control.release();
});

test("WebUI offers and sends session approval only for supported requests", async () => {
  const machine = fakeMachine({ "thread/queue/list": () => ({ data: [], nextCursor: null }) });
  const control = new ThreadControl();
  control.connect("t1", machine);

  const base = { threadId: "t1", turnId: "turn1", itemId: "item1", startedAtMs: 1000 };
  const cases = [
    [
      "item/commandExecution/requestApproval",
      { kind: "command", availableDecisions: ["acceptForSession"] },
      true,
    ],
    [
      "item/commandExecution/requestApproval",
      { kind: "humanCommand", availableDecisions: ["acceptForSession"] },
      false,
    ],
    [
      "item/commandExecution/requestApproval",
      {
        kind: "command",
        availableDecisions: ["acceptForSession"],
        networkApprovalContext: { host: "example.com", protocol: "https" },
      },
      false,
    ],
    ["item/fileChange/requestApproval", { grantRoot: null, reason: null }, true],
    ["item/fileChange/requestApproval", { grantRoot: "/workspace" }, false],
    [
      "shellGuard/requestApproval",
      { kind: "remoteWrite", executable: "git", argv: ["push"] },
      true,
    ],
    ["shellGuard/requestApproval", { kind: "sudo", executable: "sudo", argv: ["id"] }, false],
  ];
  for (const [index, [method, fields, canRemember]] of cases.entries()) {
    const id = index + 1;
    machine.emitServerRequest({ id, method, params: { ...base, ...fields } });
    const approval = control.prompts.approvals[0];
    if (!canRemember) {
      assert.deepEqual(
        approval.choices.map(({ decision }) => decision),
        ["accept", "decline"],
      );
      assert.equal(await control.decideApproval(approval, 0), undefined);
      continue;
    }
    const remember = approval.choices.find(({ label }) => label === "Allow for session");
    assert.equal(await control.decideApproval(approval, remember.id), undefined);
    assert.deepEqual(machine.responses.at(-1), {
      id,
      result:
        method === "shellGuard/requestApproval"
          ? { decision: "acceptForSession", reason: null }
          : { decision: "acceptForSession" },
    });
  }
  assert.equal(control.prompts.approvals.length, 0);
  control.release();
});

test("question answers send one-based choices, text without a choice, and skips", async () => {
  const machine = fakeMachine();
  const control = new ThreadControl();
  control.connect("t1", machine);
  const call = {
    id: "r1",
    requestId: "r1",
    threadId: "t1",
    blocking: true,
    questions: [
      { id: "choice", options: [{ label: "First option" }] },
      { id: "written", options: [{ label: "First option" }] },
      { id: "skipped" },
    ],
  };
  const answers = questionAnswers(call, {
    choice: { ...questionDraft(call.questions[0]), choice: 0, text: "old text", note: "A note" },
    written: {
      ...questionDraft(call.questions[1]),
      choice: 1,
      text: "My answer",
      note: "old note",
    },
    skipped: {
      ...questionDraft(call.questions[2]),
      choice: "skip",
      text: "old text",
      note: "old note",
    },
  });
  assert.equal(await control.answerQuestions(call, answers, AbortSignal.timeout(1000)), undefined);
  assert.deepEqual(machine.responses, [
    {
      id: "r1",
      result: {
        answers: [
          { id: "choice", choice: 1, note: "A note" },
          { id: "written", other: "My answer" },
          { id: "skipped", skipped: true },
        ],
      },
    },
  ]);
});

test("question answers limit the selected image drafts together and keep hidden images out", () => {
  const first = { id: "first", options: [{ label: "A" }] };
  const second = { id: "second" };
  const call = { blocking: true, questions: [first, second] };
  const firstImage = { id: "red", file: { size: 17 * 1024 * 1024 } };
  const secondImage = { id: "blue", file: { size: 16 * 1024 * 1024 } };
  const drafts = {
    first: { ...questionDraft(first), choice: 1, items: [firstImage] },
    second: { ...questionDraft(second), items: [secondImage] },
  };
  assert.throws(() => questionAnswers(call, drafts), /Uploads exceed the 32 MiB limit/);
  drafts.first.choice = 0;
  const [choice, other] = questionAnswers(call, drafts);
  assert.equal(choice.choice, 1);
  assert.equal(choice.items, undefined);
  assert.deepEqual(other.items, [secondImage]);
  drafts.first.choice = 1;
  secondImage.file.size -= 1024 * 1024;
  assert.deepEqual(
    questionAnswers(call, drafts).map((answer) => answer.items),
    [[firstImage], [secondImage]],
  );
});

test("paging resolves an older question from compact replies in newer turns", async () => {
  const asked = {
    id: "ask",
    type: "agentMessage",
    text: "Choose a channel.",
    delivery: "async",
    questions: [
      { id: "q8", header: null, question: "Choose a channel.", options: [{ label: "Stable" }] },
      { id: "q9", header: null, question: "Any\ncaveats?", options: null },
      { id: "q10", header: null, question: "Tell us more.", options: null },
      { id: "q11", header: null, question: "Any special steps?", options: null },
      { id: "q12", header: null, question: "Who should we notify?", options: null },
    ],
  };
  const reply =
    '<question_answers>[{"id":"q8","choice":1,"note":"Only this workspace."}]</question_answers>';
  const selection =
    "\n\n---\nUser selections:\n- From the log:\n  ```\n  ## My request for Codex:\n  ```";
  const liveTerminalReply =
    '<question_answers>[{"id":"q10","other":"See the log."}]</question_answers>';
  const savedTerminalReply =
    "# Context from my IDE setup:\n\n## Open tabs:\n- notes.md" +
    '\n## My request for Codex:\n<question_answers>[{"id":"q11","skipped":true}]</question_answers>' +
    selection;
  const embedded = '<question_answers>[{"id":"q12","other":"No one."}]</question_answers>';
  const legacyReply = `<send_user_message_question_reply>${JSON.stringify([
    {
      questionItemId: '["request_user_input_async","previous-item-id",1]',
      question: "Any caveats?",
      answer: "Beta workspace only.",
    },
  ])}</send_user_message_question_reply>`;
  const machine = fakeMachine({
    "thread/resume": () =>
      resumedThread("t1", {
        nextCursor: "earlier",
        data: [
          {
            id: "new",
            items: [
              {
                type: "userMessage",
                id: "answer",
                content: [
                  { type: "text", text: reply },
                  { type: "image", fileId: "attachment" },
                ],
              },
              {
                type: "userMessage",
                id: "quote",
                content: [{ type: "text", text: `Example: ${reply}` }],
              },
              {
                type: "userMessage",
                id: "earlier-client",
                content: [{ type: "text", text: legacyReply }],
              },
              {
                type: "userMessage",
                id: "live-terminal",
                content: [
                  { type: "text", text: liveTerminalReply },
                  { type: "text", text: selection },
                ],
              },
              {
                type: "userMessage",
                id: "retained-terminal",
                content: [{ type: "text", text: savedTerminalReply }],
              },
              {
                type: "userMessage",
                id: "literal-envelope",
                content: [
                  { type: "text", text: embedded },
                  { type: "text", text: "This is an example." },
                ],
              },
              {
                id: "announcement",
                type: "agentMessage",
                delivery: "async",
                text: "Separate update.",
              },
            ],
          },
        ],
      }),
    "thread/turns/list": ({ cursor }) =>
      cursor === "earlier"
        ? { nextCursor: "start", data: [{ id: "old", items: [asked] }] }
        : { data: [] },
  });
  const stream = new Stream();
  stream.connect("t1", machine);
  await stream.refresh();
  assert.deepEqual(
    stream.transcriptEntries.map(({ kind, text }) => ({ kind, text })),
    [
      { kind: "user", text: `Example: ${reply}` },
      { kind: "question", text: undefined },
      { kind: "user", text: `${embedded}\nThis is an example.` },
      { kind: "assistant", text: "Separate update." },
    ],
  );
  assert.equal(await stream.earlier(), true);
  assert.deepEqual(
    stream.main.questions.flatMap((call) => call.questions.map((q) => q.id)),
    ["q9", "q12"],
  );
  assert.equal(await stream.earlier(), false);
  assert.equal(stream.hasEarlier, false);
  assert.deepEqual(
    stream.main.questions.flatMap((call) => call.questions.map((q) => q.id)),
    ["q12"],
  );
  const [questionEntry] = stream.transcriptEntries;
  assert.equal(questionEntry.kind, "question");
  assert.deepEqual(
    questionEntry.values[0].questions.map(({ question, answer, note, skipped }) => ({
      question,
      answer,
      note,
      skipped,
    })),
    [
      {
        question: "Choose a channel.",
        answer: "Stable",
        note: "Only this workspace.",
        skipped: undefined,
      },
      {
        question: "Any\ncaveats?",
        answer: "Beta workspace only.",
        note: undefined,
        skipped: undefined,
      },
      { question: "Tell us more.", answer: "See the log.", note: undefined, skipped: undefined },
      { question: "Any special steps?", answer: undefined, note: undefined, skipped: true },
      { question: "Who should we notify?", answer: undefined, note: undefined, skipped: undefined },
    ],
  );
  assert.deepEqual(
    stream.transcriptEntries.map(({ kind }) => kind),
    ["question", "user", "question_reply", "question_reply", "question_reply", "user", "assistant"],
  );
  await stream.close();
});

test("delayed async question answers emit a compact anchor without repeating the Q&A", async () => {
  const asked = {
    id: "ask-batch",
    type: "agentMessage",
    delivery: "async",
    text: "Two quick decisions.",
    questions: [
      {
        id: "q1",
        header: "Environment",
        question: "Which environment should we deploy to?",
        options: [{ label: "Staging" }, { label: "Production", recommended: true }],
      },
      {
        id: "q2",
        header: "Rollout",
        question: "Should we notify beta users?",
        options: [{ label: "Yes" }, { label: "No" }],
      },
    ],
  };
  const machine = fakeMachine({
    "thread/resume": () =>
      resumedThread("t-delayed", {
        data: [
          {
            id: "turn-1",
            items: [
              asked,
              {
                id: "reply-immediate",
                type: "userMessage",
                content: [
                  {
                    type: "text",
                    text: '<question_answers>[{"id":"q1","choice":2}]</question_answers>',
                  },
                ],
              },
              {
                id: "work-mid",
                type: "agentMessage",
                text: "Proceeding with Production while waiting on rollout.",
              },
              {
                id: "reply-delayed",
                type: "userMessage",
                content: [
                  {
                    type: "text",
                    text: '<question_answers>[{"id":"q2","choice":1,"note":"Friday only"}]</question_answers>',
                  },
                ],
              },
            ],
          },
        ],
      }),
  });
  const stream = new Stream();
  stream.connect("t-delayed", machine);
  await stream.refresh();
  assert.deepEqual(
    stream.transcriptEntries.map(({ kind, itemId }) => ({ kind, itemId })),
    [
      { kind: "question", itemId: "ask-batch" },
      { kind: "assistant", itemId: "work-mid" },
      { kind: "question_reply", itemId: "reply-delayed" },
    ],
  );
  const askEntry = stream.transcriptEntries[0];
  assert.deepEqual(
    askEntry.values[0].questions.map(({ answer, note }) => ({ answer, note })),
    [
      { answer: "Production", note: undefined },
      { answer: "Yes", note: "Friday only" },
    ],
  );
  const anchorEntry = stream.transcriptEntries[2];
  assert.equal(anchorEntry.text, "Rollout: Yes: Friday only");
  assert.deepEqual(anchorEntry.questionReply, {
    targetTurnId: "turn-1",
    targetItemId: "ask-batch",
    targetSeq: askEntry.seq,
    items: [{ label: "Rollout", answer: "Yes: Friday only" }],
  });
  await stream.close();
});

test("paged history does not apply a legacy reply to a newer matching question", async () => {
  const asks = ["q1", "q2"].map((id) => ({
    id: `item-${id}`,
    type: "agentMessage",
    text: "Any caveats?",
    delivery: "async",
    questions: [{ id, question: "Any caveats?" }],
  }));
  asks[1].questions.push({ id: "q3", question: "Is this a test?" });
  const legacy = JSON.stringify([
    {
      questionItemId: '["request_user_input_async","previous-item-id",0]',
      question: "Any caveats?",
      answer: "Beta workspace only.",
    },
    {
      questionItemId: '["request_user_input_async","item-q2",1]',
      question: "Is this a test?",
      answer: "Yes.",
    },
  ]);
  const answer = {
    id: "answer",
    type: "userMessage",
    content: [
      {
        type: "text",
        text: `<send_user_message_question_reply>${legacy}</send_user_message_question_reply>`,
      },
    ],
  };
  const machine = fakeMachine({
    "thread/resume": () =>
      resumedThread("thread", {
        nextCursor: "earlier",
        data: [{ id: "new", items: [asks[1], answer] }],
      }),
    "thread/turns/list": () => ({ data: [{ id: "old", items: [asks[0]] }] }),
  });
  const stream = new Stream();
  stream.connect("thread", machine);
  const pending = () =>
    stream.main.questions.flatMap(({ questions }) => questions.map(({ id }) => id));
  const readableAnswer = () => stream.transcriptEntries.at(-1)?.values;
  const expectedAnswer = [
    {
      kind: "question",
      verb: "Answer",
      questions: [{ question: "Any caveats?", answer: "Beta workspace only." }],
    },
  ];
  await stream.refresh();
  assert.deepEqual(pending(), ["q2"]);
  assert.deepEqual(readableAnswer(), expectedAnswer);
  assert.equal(await stream.earlier(), true);
  assert.deepEqual(pending(), ["q1", "q2"]);
  assert.deepEqual(readableAnswer(), expectedAnswer);
  await stream.close();
});

test("rewind summaries distinguish identical replies to different question IDs", () => {
  const labels = ["q4", "q7"].map(
    (id) =>
      itemToEntry(
        {
          id,
          type: "userMessage",
          content: [
            {
              type: "text",
              text: `<question_answers>[{"id":"${id}","choice":1}]</question_answers>`,
            },
          ],
        },
        0,
        0,
        "turn",
      ).text,
  );
  assert.deepEqual(labels, ["Question answer: q4: Option 1", "Question answer: q7: Option 1"]);
});

test("guard secrets stay separate from approvals, question answers and retained drafts", async () => {
  const machine = fakeMachine();
  machine.endpoint = "https://box.example";
  const previous = globalThis.isSecureContext;
  globalThis.isSecureContext = true;
  const control = new ThreadControl();
  const replies = [];
  machine.respondSecret = (req, value) => {
    replies.push([req, value]);
    return true;
  };
  try {
    control.connect("t1", machine);
    const request = {
      id: 11,
      method: "shellGuard/requestSecret",
      params: {
        threadId: "t1",
        kind: "sudoPassword",
        executable: "/usr/bin/sudo",
        argv: ["sudo", "cat", "a b"],
      },
    };
    machine.emitServerRequest(request);
    machine.emitServerRequest(request);
    machine.emitServerRequest({ ...request, id: 12 });
    assert.equal(control.prompts.approvals.length, 2);
    const [first, second] = control.prompts.approvals;
    assert.equal(first.subject, "/usr/bin/sudo cat 'a b'");
    assert.deepEqual(first.choices, []);
    assert.ok(await control.decideApproval(first, 0));
    assert.ok(control.answerSecret(second, "wrong"));
    assert.equal(control.answerSecret(first, " 1 fixture "), undefined);
    assert.ok(control.answerSecret(first, "stale"));
    machine.emitNotification({
      method: "serverRequest/resolved",
      params: { threadId: "t1", requestId: 12 },
    });
    assert.ok(control.answerSecret(second, "retired"));
    assert.deepEqual(replies, [[request, " 1 fixture "]]);
    assert.deepEqual(machine.responses, []);
    assert.deepEqual(control.prompts, { approvals: [], questions: [] });
  } finally {
    control.release();
    globalThis.isSecureContext = previous;
  }
});

test("secret user-input prompts are blocked from remote answering", async () => {
  const machine = fakeMachine({ "thread/queue/list": () => ({ data: [], nextCursor: null }) });
  const control = new ThreadControl();
  control.connect("t1", machine);
  machine.emitServerRequest({
    id: 12,
    method: "item/tool/requestUserInput",
    params: {
      threadId: "t1",
      turnId: "turn1",
      itemId: "item1",
      isBlocking: true,
      autoResolutionMs: null,
      questions: [
        {
          id: "q1",
          header: "API key",
          question: "Enter secret key",
          isOther: true,
          isSecret: true,
          options: null,
        },
      ],
    },
  });
  assert.equal(control.prompts.questions.length, 1);
  assert.equal(control.prompts.questions[0].secretBlocked, true);
  const err = await control.answerQuestions(
    control.prompts.questions[0],
    [{ question: "q1", text: "super-secret" }],
    AbortSignal.timeout(1000),
  );
  assert.match(err, /locally/);
  assert.equal(machine.responses.length, 0);
  assert.equal(machine.errorResponses.length, 0);
  control.release();
});

test("unrecognized server requests return JSON-RPC -32601 while thread-mismatched prompts are ignored", () => {
  const machine = fakeMachine({ "thread/queue/list": () => ({ data: [], nextCursor: null }) });
  const control = new ThreadControl();
  control.connect("t1", machine);

  // Known prompt method for a different thread must be ignored, not rejected.
  machine.emitServerRequest({
    id: 21,
    method: "item/commandExecution/requestApproval",
    params: {
      threadId: "other-thread",
      turnId: "turn1",
      itemId: "item1",
      command: "ls",
    },
  });
  assert.equal(control.prompts.approvals.length, 0);
  assert.equal(machine.errorResponses.length, 0);

  // Terminal-handled permission prompts must be ignored, not auto-denied.
  machine.emitServerRequest({
    id: 215,
    method: "item/permissions/requestApproval",
    params: {
      threadId: "t1",
      turnId: "turn1",
      itemId: "item1",
    },
  });
  assert.equal(control.prompts.approvals.length, 0);
  assert.equal(machine.errorResponses.length, 0);

  // Unrecognized server request method must be rejected with -32601.
  machine.emitServerRequest({
    id: 22,
    method: "unknown/unsupportedMethod",
    params: { threadId: "t1" },
  });
  assert.equal(control.prompts.approvals.length, 0);
  assert.equal(control.prompts.questions.length, 0);
  assert.deepEqual(machine.errorResponses, [
    {
      id: 22,
      code: -32601,
      message: "unsupported web client server request: unknown/unsupportedMethod",
    },
  ]);
  control.release();
});

const labelView = (text) =>
  JSON.stringify({
    type: "ui",
    version: 1,
    nodes: [{ kind: "Value", props: { value: text } }],
  });

test("assistant UI patches splice UTF-8, recover from resume, then yield to committed text", async () => {
  const threadId = "interactive";
  const turnId = "turn";
  const item = { id: "answer", type: "agentMessage", text: "" };
  const snapshot = (revision, text) => ({ revision, view: labelView(text) });
  let live = item;
  const machine = fakeMachine({
    "thread/resume": () =>
      resumedThread(threadId, {
        data: [{ id: turnId, status: "inProgress", items: [live] }],
      }),
  });
  const stream = new Stream();
  stream.connect(threadId, machine);
  await stream.refresh();
  const emit = (method, params) =>
    machine.emitNotification({ method, params: { threadId, turnId, ...params } });
  const patch = (revision, insert, start = 0, remove = 0, delta = "") =>
    emit("item/agentMessage/delta", {
      itemId: item.id,
      delta,
      ui: { revision, start, remove, insert },
    });
  const feed = stream.main;
  patch(1, labelView("漢🙂"));
  const first = stream.entry(1);
  assert.deepEqual(first.ui, snapshot(1, "漢🙂"));
  assert.equal(first.text, "");
  const offset = new TextEncoder().encode(first.ui.view.split("🙂")[0]).length;
  patch(1, "duplicate");
  patch(2, "bad", offset + 1);
  patch(2, "bad", offset, 2);
  patch(2, "bad", offset, 999);
  patch(2, "x".repeat(65536), offset);
  assert.equal(stream.entry(1), first);
  patch(2, "é", offset, 4);
  patch(1, "older");
  assert.deepEqual(stream.entry(1).ui, snapshot(2, "漢é"));
  assert.equal(stream.main, feed);

  live = { ...item, ui: snapshot(4, "recovered") };
  patch(4, "wrong base");
  patch(4, "still recovering");
  await new Promise(setImmediate);
  assert.equal(machine.requests.filter((r) => r.method === "thread/resume").length, 2);
  assert.deepEqual(stream.entry(1).ui, live.ui);
  live = { ...item, ui: snapshot(8, "reconnected") };
  machine.emitOpen();
  await stream.refresh();
  assert.deepEqual(stream.entry(1).ui, live.ui);
  patch(9, "!", live.ui.view.indexOf("reconnected") + "reconnected".length);
  assert.deepEqual(stream.entry(1).ui, snapshot(9, "reconnected!"));

  const committed = "```mekugi-view\n" + labelView("reconnected!") + "\n```\n";
  patch(1, labelView("next"), 0, 0, committed);
  assert.equal(stream.entry(1).text, committed);
  assert.deepEqual(stream.entry(1).ui, snapshot(1, "next"));
  const fallback = "```jsx\n<Bad>\n```";
  emit("item/agentMessage/delta", { itemId: item.id, delta: fallback });
  assert.equal(stream.entry(1).ui, undefined);
  assert.equal(stream.entry(1).text, committed + fallback);
  patch(1, labelView("superseded"));
  emit("item/completed", { item: { ...item, text: committed } });
  patch(1, labelView("late"));
  assert.equal(stream.entry(1).text, committed);
  assert.equal(stream.entry(1).ui, undefined);
  await stream.close();
});

test("the async answer jump uses question prose, not the interactive view payload", async () => {
  const call = {
    id: "ask",
    type: "agentMessage",
    delivery: "async",
    text: '```mekugi-view\n{"version":1,"type":"ui","nodes":[{"kind":"Divider"}]}\n```\n\nHow long?',
  };
  const items = [
    { ...call, questions: [{ id: "q1", question: "How long?" }] },
    { id: "next", type: "agentMessage", text: "An update." },
    {
      id: "reply",
      type: "userMessage",
      content: [
        {
          type: "text",
          text: '<question_answers>[{"id":"q1","other":"Ten"}]</question_answers>',
        },
      ],
    },
  ];
  const machine = fakeMachine({
    "thread/resume": () => resumedThread("loan", { data: [{ id: "turn", items }] }),
  });
  const stream = new Stream();
  stream.connect("loan", machine);
  await stream.refresh();
  assert.equal(stream.entry(1).values[0].questions[0].text, call.text);
  assert.equal(stream.entry(3).questionReply.items[0].label, "How long?");
  await stream.close();
});

test("interruption without a final item keeps prose but drops the unfinished UI", async () => {
  const threadId = "interrupted";
  const turn = { id: "turn", status: "inProgress", items: [] };
  const machine = fakeMachine({
    "thread/resume": () => resumedThread(threadId, { data: [turn] }),
  });
  const stream = new Stream();
  stream.connect(threadId, machine);
  await stream.refresh();
  const ui = { revision: 5, view: '{"type":"ui","version":1,"nodes":[{"kind":"Divider"}]}' };
  const item = { type: "agentMessage", id: "answer", text: "Started", ui };
  machine.emitNotification({ method: "item/started", params: { threadId, turnId: turn.id, item } });
  assert.deepEqual(stream.entry(1).ui, ui);
  machine.emitNotification({
    method: "turn/completed",
    params: { threadId, turn: { ...turn, status: "interrupted" } },
  });
  assert.equal(stream.entry(1).text, item.text);
  assert.equal(stream.entry(1).ui, undefined);
  await stream.close();
});

test("side answers recover live UI on reconnect and seal without duplicating the view", async () => {
  const threadId = "side";
  const turnId = "s1";
  const view = '{"type":"ui","version":1,"nodes":[{"kind":"Divider"}]}';
  const item = { id: "a", type: "agentMessage", text: "Answer\n", ui: { revision: 3, view } };
  const machine = fakeMachine({
    "thread/fork": () => ({ thread: { id: threadId } }),
    "turn/start": () => ({ turn: { id: turnId } }),
    "thread/resume": () =>
      resumedThread(threadId, {
        data: [{ id: turnId, status: "inProgress", items: [item] }],
      }),
  });
  const answer = new SideAnswer(machine, "main");
  await answer.ask("Compare", []);
  const emit = (method, params) =>
    machine.emitNotification({ method, params: { threadId, turnId, ...params } });
  emit("item/agentMessage/delta", {
    itemId: item.id,
    delta: "",
    ui: { revision: 1, start: 0, remove: 0, insert: view },
  });
  assert.equal(answer.exchanges[0].ui.get(item.id).revision, 1);
  machine.emitOpen();
  await new Promise(setImmediate);
  assert.deepEqual(answer.exchanges[0].ui.get(item.id), item.ui);
  const text = item.text + "```mekugi-view\n" + view + "\n```";
  emit("item/completed", { item: { ...item, text, ui: undefined } });
  assert.equal(answer.exchanges[0].messages.get(item.id), text);
  assert.equal(answer.exchanges[0].ui.size, 0);
  await answer.close();
});

test("Stream hydrates via thread/resume and applies live ServerNotification deltas", async () => {
  const machine = fakeMachine({
    "thread/resume": () => ({
      thread: {
        id: "t1",
        sessionId: "s1",
        forkedFromId: null,
        parentThreadId: null,
        preview: "Hello",
        ephemeral: false,
        section: null,
        sectionEnteredAt: null,
        projectId: null,
        historyMode: "full",
        modelProvider: "openai",
        model: "gpt-5",
        reasoningEffort: "medium",
        serviceTier: null,
        contextTokens: 100,
        contextWindow: 128000,
        completedCompactions: 0,
        agentStatus: null,
        createdAt: 1700000000,
        updatedAt: 1700000000,
        recencyAt: null,
        status: { type: "idle" },
        path: null,
        cwd: "/repo",
        cliVersion: "0.1",
        originator: null,
        source: "cli",
        threadSource: null,
        agentNickname: null,
        agentRole: null,
        gitInfo: null,
        name: "My Thread",
        turns: [],
      },
      model: "gpt-5",
      modelProvider: "openai",
      serviceTier: null,
      disabledPluginIds: [],
      cwd: "/repo",
      instructionSources: [],
      approvalPolicy: "on-request",
      approvalsReviewer: "user",
      sandbox: { type: "workspaceWrite" },
      reasoningEffort: "medium",
      turnsBackwardsCursor: null,
      itemsBackwardsCursor: null,
    }),
    "thread/subtree/list": () => ({ data: [], nextCursor: null, backwardsCursor: null }),
    "thread/changes/read": () => ({
      threadId: "t1",
      workspace: "/repo",
      changes: [],
      files: [],
      totalAdditions: 0,
      totalDeletions: 0,
    }),
  });

  const s = new Stream();
  s.connect("t1", machine);
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(s.session?.title, "My Thread");
  assert.equal(s.session?.model, "gpt-5");

  machine.emitNotification({
    method: "turn/started",
    params: {
      threadId: "t1",
      turn: {
        id: "turn-1",
        rootTurnId: null,
        items: [],
        itemsView: "full",
        status: "inProgress",
        error: null,
        startedAt: 1700000001,
        completedAt: null,
        durationMs: null,
      },
    },
  });
  assert.equal(s.activeTurnId, "turn-1");

  machine.emitNotification({
    method: "item/started",
    params: {
      threadId: "t1",
      turnId: "turn-1",
      startedAtMs: 1700000001000,
      item: {
        type: "agentMessage",
        id: "msg-1",
        text: "Hel",
        moderation: null,
        phase: null,
        memoryCitation: null,
        delivery: null,
        questions: null,
      },
    },
  });
  const structure = s.main;
  machine.emitNotification({
    method: "item/agentMessage/delta",
    params: { threadId: "t1", turnId: "turn-1", itemId: "msg-1", delta: "lo!" },
  });
  assert.equal(s.main, structure);
  assert.equal(s.entry(1).text, "Hello!");

  machine.emitNotification({
    method: "thread/started",
    params: {
      thread: {
        id: "t-child",
        sessionId: "s2",
        forkedFromId: null,
        parentThreadId: "t1",
        preview: "Child task",
        ephemeral: true,
        section: null,
        sectionEnteredAt: null,
        projectId: null,
        historyMode: "full",
        modelProvider: "openai",
        model: "gpt-5",
        reasoningEffort: "medium",
        serviceTier: null,
        contextTokens: 0,
        contextWindow: 128000,
        completedCompactions: 0,
        agentStatus: null,
        createdAt: 1700000002,
        updatedAt: 1700000002,
        recencyAt: null,
        status: { type: "active", activeFlags: [] },
        path: null,
        cwd: "/repo",
        cliVersion: "0.1",
        originator: null,
        source: "subagent",
        threadSource: null,
        agentNickname: "worker",
        agentRole: "worker",
        gitInfo: null,
        name: "worker",
        turns: [],
      },
    },
  });
  assert.ok(s.roster.agents.some((a) => a.thread === "t-child"));

  s.close();
  assert.ok(
    machine.requests.some((r) => r.method === "thread/unsubscribe" && r.params.threadId === "t1"),
  );
});

test("warm thread selection retains history, receives offscreen events and resumes only after reconnect", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const machine = fakeMachine({
    "thread/resume": ({ threadId }) => ({
      thread: { id: threadId, cwd: "/repo", status: { type: "idle" }, turns: [] },
      initialTurnsPage: {
        data: [{ id: "recent", items: [{ id: "item", type: "agentMessage", text: threadId }] }],
        nextCursor: "older",
      },
    }),
    "thread/turns/list": ({ threadId }) => ({
      data: [
        { id: "old", items: [{ id: "item", type: "agentMessage", text: `${threadId} older` }] },
      ],
    }),
  });
  const count = (method, id) =>
    machine.requests.filter((entry) => entry.method === method && entry.params.threadId === id)
      .length;
  const threads = new ThreadStreams();
  threads.connect("a", machine);
  const a = threads.current;
  await a.refresh();
  assert.equal(await a.earlier(), true);
  const retained = a.entry(1);

  threads.connect("b", machine);
  const b = threads.current;
  await b.refresh();
  machine.emitNotification({
    method: "item/agentMessage/delta",
    params: { threadId: "a", turnId: "recent", itemId: "item", delta: " streamed" },
  });
  assert.equal(b.entry(1).text, "b");
  threads.connect("a", machine);
  assert.equal(threads.current, a);
  assert.equal(a.entry(1), retained);
  assert.equal(a.entry(2).text, "a streamed");
  assert.equal(count("thread/resume", "a"), 1);
  assert.equal(count("thread/unsubscribe", "a"), 0);

  machine.emitOpen();
  await a.refresh();
  assert.equal(count("thread/resume", "a"), 2);
  assert.equal(count("thread/resume", "b"), 1);
  assert.equal(a.entry(1).text, "a older");
  assert.equal(a.hasEarlier, false);

  t.mock.timers.tick(5 * 60_000);
  assert.equal(b.threadId, undefined);
  assert.equal(threads.current, a);
  assert.equal(count("thread/unsubscribe", "a"), 0);
  threads.release("a", machine);
  t.mock.timers.tick(5 * 60_000);
  assert.equal(count("thread/unsubscribe", "a"), 1);
});

test("eviction orders a pending resume, unsubscribe, and subsequent reopen of the same thread", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const firstResume = Promise.withResolvers();
  const evicting = Promise.withResolvers();
  const unsubscribe = Promise.withResolvers();
  let aResumes = 0;
  const machine = fakeMachine({
    "thread/resume": ({ threadId }) => {
      if (threadId === "a" && ++aResumes === 1) return firstResume.promise;
      return resumedThread(threadId);
    },
    "thread/unsubscribe": ({ threadId }) => {
      if (threadId !== "a") return {};
      evicting.resolve();
      return unsubscribe.promise;
    },
  });
  const threads = new ThreadStreams();
  threads.connect("a", machine);
  for (const id of ["b", "c", "d", "e", "f", "g"]) threads.connect(id, machine);
  threads.connect("a", machine);
  assert.equal(aResumes, 1);
  assert.ok(
    !machine.requests.some(
      (req) => req.method === "thread/unsubscribe" && req.params.threadId === "a",
    ),
  );

  firstResume.resolve(resumedThread("a"));
  await evicting.promise;
  assert.equal(aResumes, 1);
  unsubscribe.resolve({ status: "unsubscribed" });
  await threads.current.refresh();
  assert.equal(aResumes, 2);
  assert.equal(threads.current.session.thread, "a");
});

test("reconnect joins earlier history, then applies live deltas and keeps the fresh terminal list", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const root = resumedThread("a").thread;
  const child = { ...root, id: "b", parentThreadId: root.id };
  let processId = "before-reconnect";
  let failTerminalRead = false;
  let latest = transcriptTurnPage(10, 6, "after6");
  const gapPageRequested = Promise.withResolvers();
  const gapPage = Promise.withResolvers();
  const machine = fakeMachine({
    "thread/resume": ({ threadId }) =>
      threadId === root.id ? resumedThread(root.id, latest) : { thread: child },
    "thread/subtree/list": () => ({ data: [root, child] }),
    "thread/backgroundTerminals/list": ({ threadId }) => {
      if (threadId !== root.id) return { data: [] };
      if (failTerminalRead) {
        failTerminalRead = false;
        throw new Error("Terminal list temporarily unavailable");
      }
      return { data: [{ processId }] };
    },
    "thread/turns/list": ({ cursor }) => {
      if (cursor === "after6") return transcriptTurnPage(5, 1);
      if (cursor === "after33") return transcriptTurnPage(32, 13, "after13");
      assert.equal(cursor, "after13");
      gapPageRequested.resolve();
      return gapPage.promise;
    },
  });
  const threads = new ThreadStreams();
  threads.connect(root.id, machine);
  const stream = threads.current;
  await stream.refresh();
  assert.equal(await stream.earlier(), true);
  threads.connect(child.id, machine);
  await threads.current.refresh();
  threads.connect(root.id, machine);
  const visibleText = () => stream.transcriptEntries.map(({ seq }) => stream.entry(seq).text);
  const retained = visibleText();
  const notifyTerminalChange = () =>
    machine.emitNotification({
      method: "thread/backgroundTerminals/changed",
      params: { threadId: root.id },
    });

  latest = transcriptTurnPage(37, 33, "after33");
  machine.emitOpen();
  await gapPageRequested.promise;
  processId = "during-catch-up";
  notifyTerminalChange();
  await new Promise(setImmediate);
  assert.deepEqual(stream.processes, [{ processId, threadId: root.id }]);

  processId = "after-reconnect";
  failTerminalRead = true;
  notifyTerminalChange();
  machine.emitNotification({
    method: "item/agentMessage/delta",
    params: { threadId: "a", turnId: "t37", itemId: "m37", delta: " streamed" },
  });
  assert.deepEqual(visibleText(), retained);
  gapPage.resolve(transcriptTurnPage(12, 1));
  await stream.refresh();

  const expected = Array.from({ length: 36 }, (_, index) => `turn ${index + 1}`);
  assert.deepEqual(visibleText(), [...expected, "turn 37 streamed"]);
  assert.equal(stream.hasEarlier, false);
  await new Promise(setImmediate);
  assert.deepEqual(stream.processes, [{ processId: "after-reconnect", threadId: root.id }]);
  await stream.close();
});

test("retained command previews only read visible or replaced output", async () => {
  let reads = 0;
  const items = Array.from({ length: 871 }, (_, index) => ({
    ...approvalCommand(`cmd${index}`, "completed"),
    get aggregatedOutput() {
      reads++;
      return "line\n".repeat(2000);
    },
  }));
  const machine = fakeMachine({
    "thread/resume": () => resumedThread("a", { data: [{ id: "t", items }] }),
  });
  const stream = new Stream();
  stream.connect("a", machine);
  await stream.refresh();
  const previews = () =>
    stream.transcriptEntries.map(({ seq }) => stream.entry(seq).values[0].tail.at(-1));
  assert.equal(previews().length, 40);
  const initial = reads;
  const complete = (item) =>
    machine.emitNotification({
      method: "item/completed",
      params: { threadId: "a", turnId: "t", item },
    });
  complete({ id: "reply", type: "agentMessage", text: "ok" });
  const last = stream.transcriptEntries.at(-2);
  assert.equal(stream.entry(last.seq).values[0].tail.at(-1), "line");
  const rebuilt = reads;
  complete({ ...approvalCommand(last.itemId, "completed"), aggregatedOutput: "updated" });
  assert.deepEqual(stream.entry(last.seq).values[0].tail, ["updated"]);
  assert.deepEqual({ initial, rebuilt }, { initial: 40, rebuilt: 40 });
  await stream.close();
});

test("a tool-heavy turn reveals older retained items without requesting a native page", async () => {
  const items = Array.from({ length: 90 }, (_, index) => ({
    id: `m${index + 1}`,
    type: "agentMessage",
    text: `item ${index + 1}`,
  }));
  const machine = fakeMachine({
    "thread/resume": () => resumedThread("a", { data: [{ id: "t", items }] }),
  });
  const stream = new Stream();
  stream.connect("a", machine);
  await stream.refresh();
  const shown = () => stream.transcriptEntries.map(({ itemId }) => itemId);
  assert.deepEqual(
    shown(),
    items.slice(-40).map(({ id }) => id),
  );
  assert.equal(stream.hasEarlier, true);
  assert.equal(await stream.earlier(), true);
  assert.deepEqual(
    shown(),
    items.slice(-80).map(({ id }) => id),
  );
  assert.equal(await stream.earlier(), true);
  assert.deepEqual(
    shown(),
    items.map(({ id }) => id),
  );
  assert.equal(stream.hasEarlier, false);
  assert.equal(await stream.earlier(), false);
  assert.ok(!machine.requests.some(({ method }) => method === "thread/turns/list"));
  await stream.close();
});

test("a project switch updates only the matching live thread", async () => {
  const thread = { id: "t1", cwd: "/old", status: { type: "idle" }, turns: [] };
  const machine = fakeMachine({
    "thread/resume": () => ({ thread }),
    "thread/subtree/list": () => ({ data: [] }),
  });
  const stream = new Stream();
  stream.connect(thread.id, machine);
  await stream.refresh();
  const move = (threadId) =>
    machine.emitNotification({
      method: "thread/settings/updated",
      params: { threadId, threadSettings: { cwd: "/new" } },
    });
  move("other");
  assert.equal(stream.session.workspace, "/old");
  move(thread.id);
  assert.equal(stream.session.workspace, "/new");
  await stream.close();
});

test("approvalPolicy syncs from thread/resume, thread/settings/updated, and updateSettings", async () => {
  const thread = { id: "t1", cwd: "/repo", status: { type: "idle" }, turns: [] };
  const machine = fakeMachine({
    "thread/resume": () => ({
      thread,
      approvalPolicy: "on-request",
      approvalsReviewer: "auto_review",
    }),
    "thread/subtree/list": () => ({ data: [] }),
    "thread/settings/update": () => ({}),
  });
  const stream = new Stream();
  stream.connect(thread.id, machine);
  await stream.refresh();
  assert.equal(stream.session.approvalPolicy, "on-request");
  assert.equal(stream.session.approvalsReviewer, "auto_review");
  machine.emitNotification({
    method: "thread/settings/updated",
    params: {
      threadId: thread.id,
      threadSettings: { approvalPolicy: "never", approvalsReviewer: "user" },
    },
  });
  assert.equal(stream.session.approvalPolicy, "never");
  assert.equal(stream.session.approvalsReviewer, "user");
  const control = new ThreadControl();
  control.connect(thread.id, machine, thread.id);
  assert.equal(await control.updateSettings({ approvalPolicy: "untrusted" }), undefined);
  const updateReq = machine.requests.find((r) => r.method === "thread/settings/update");
  assert.deepEqual(updateReq?.params, { threadId: thread.id, approvalPolicy: "untrusted" });
  control.release();
  await stream.close();
});

test("a retry notice belongs to the active turn and clears on model progress", async () => {
  const thread = { id: "t1", cwd: "/repo", status: { type: "idle" }, turns: [] };
  const machine = fakeMachine({
    "thread/resume": () => ({ thread }),
    "thread/subtree/list": () => ({ data: [] }),
  });
  const stream = new Stream();
  stream.connect(thread.id, machine);
  await stream.refresh();
  const turn = { id: "turn-1", status: "inProgress", itemsView: "full", items: [] };
  machine.emitNotification({ method: "turn/started", params: { threadId: thread.id, turn } });
  const message = "Retrying in 5m 00s (1/5)";
  const retry = (threadId, turnId = turn.id) =>
    machine.emitNotification({
      method: "error",
      params: { threadId, turnId, willRetry: true, error: { message } },
    });
  retry("other");
  retry(thread.id, "old");
  assert.equal(stream.retryNotice, undefined);
  retry(thread.id);
  assert.equal(stream.retryNotice, message);
  const itemStarted = (item) =>
    machine.emitNotification({
      method: "item/started",
      params: { threadId: thread.id, turnId: turn.id, item },
    });
  itemStarted({ type: "commandExecution", id: "shell", source: "userShell" });
  assert.equal(stream.retryNotice, message);
  itemStarted({ type: "agentMessage", id: "reply", text: "" });
  assert.equal(stream.retryNotice, undefined);
  retry(thread.id);
  machine.emitNotification({
    method: "turn/completed",
    params: { threadId: thread.id, turn: { ...turn, status: "interrupted" } },
  });
  assert.equal(stream.retryNotice, undefined);
  await stream.close();
});

test("a gateway spend cap ends the turn with the provider's instructions", async () => {
  const thread = { id: "t1", cwd: "/repo", status: { type: "idle" }, turns: [] };
  const machine = fakeMachine({
    "thread/resume": () => ({ thread }),
    "thread/subtree/list": () => ({ data: [] }),
  });
  const stream = new Stream();
  stream.connect(thread.id, machine);
  await stream.refresh();
  const turn = { id: "turn-1", status: "inProgress", itemsView: "full", items: [] };
  machine.emitNotification({ method: "turn/started", params: { threadId: thread.id, turn } });
  const error = {
    codexErrorInfo: "gatewaySpendLimitExceeded",
    message: "Ask in #ai-access.\nSee https://help.example/budget",
  };
  machine.emitNotification({
    method: "error",
    params: { threadId: thread.id, turnId: turn.id, willRetry: false, error },
  });
  machine.emitNotification({
    method: "turn/completed",
    params: { threadId: thread.id, turn: { ...turn, status: "failed", error } },
  });
  assert.equal(stream.retryNotice, undefined);
  assert.equal(stream.status.failure, error.message);
  assert.equal(stream.status.alert, true);
  await stream.close();
});

test("the side-answer dock receives only its own retry notice", async () => {
  const machine = fakeMachine({
    "thread/fork": () => ({ thread: { id: "side" } }),
    "turn/start": () => ({ turn: { id: "turn" } }),
  });
  const answer = new SideAnswer(machine, "main");
  await answer.ask("A question", []);
  const message = "Retrying in 5m 00s (1/5)";
  const retry = (threadId) =>
    machine.emitNotification({
      method: "error",
      params: { threadId, turnId: "turn", willRetry: true, error: { message } },
    });
  retry("main");
  assert.equal(answer.retryNotice, undefined);
  retry("side");
  assert.equal(answer.retryNotice, message);
  machine.emitNotification({
    method: "item/agentMessage/delta",
    params: { threadId: "side", turnId: "turn", itemId: "reply", delta: "Ready" },
  });
  assert.equal(answer.retryNotice, undefined);
  await answer.close();
  assert.deepEqual(machine.requests.at(-1), {
    method: "thread/delete",
    params: { threadId: "side" },
  });
});

test("live edits follow patch notifications independently of saved changes", async () => {
  let finishRead;
  const machine = fakeMachine({
    "thread/resume": () => ({
      thread: { id: "t1", cwd: "/repo", status: { type: "idle" }, turns: [] },
    }),
    "thread/subtree/list": () => ({ data: [] }),
    "thread/changes/read": ({ itemId }) =>
      itemId === "patch-1"
        ? new Promise((resolve) => (finishRead = resolve))
        : {
            workspace: "/repo",
            changes: [],
            files: [
              {
                path: "saved.txt",
                status: "modified",
                additions: 1,
                deletions: 0,
                unifiedDiff: "+saved",
              },
            ],
            totalAdditions: 1,
            totalDeletions: 0,
          },
  });
  const stream = new Stream();
  stream.connect("t1", machine);
  await stream.refresh();
  const turn = { id: "turn-1", status: "inProgress", itemsView: "full", items: [] };
  machine.emitNotification({ method: "turn/started", params: { threadId: "t1", turn } });
  const patch = (threadId, text, complete) =>
    machine.emitNotification({
      method: "item/fileChange/patchUpdated",
      params: {
        threadId,
        turnId: turn.id,
        itemId: "patch-1",
        complete,
        changes: [{ path: "live.txt", kind: { type: "add" }, diff: text }],
      },
    });
  patch("other", "+ignored");
  assert.deepEqual(stream.live, []);
  patch("t1", "first\n");
  patch("t1", "latest\n");
  assert.deepEqual(
    stream.live.map((preview) => preview.Files[0].Diff),
    ["@@ -0 +1 @@\n+latest"],
  );
  assert.deepEqual(
    stream.review.files.map((file) => file.path),
    ["saved.txt"],
  );
  patch("t1", "final\n", true);
  assert.equal(stream.live[0].Complete, true);
  machine.emitNotification({
    method: "item/completed",
    params: {
      threadId: "t1",
      turnId: turn.id,
      item: { id: "patch-1", type: "fileChange", status: "completed", changes: [] },
    },
  });
  patch("t1", "after patch finished\n");
  assert.equal(stream.live[0].Settling, true);
  assert.equal(stream.live[0].SavedPath, undefined);
  assert.match(stream.live[0].Files[0].Diff, /final/);
  finishRead({
    changes: [{ threadId: "t1", itemId: "patch-1", turnId: turn.id }],
    files: [{ absolutePath: "/repo/live.txt", unifiedDiff: "@@ -0 +1 @@\n+retained" }],
  });
  await new Promise(setImmediate);
  assert.equal(stream.live[0].Complete, true);
  assert.equal(stream.live[0].SavedPath, "/repo/live.txt");
  assert.match(stream.live[0].Files[0].Diff, /final/);
  machine.emitNotification({
    method: "turn/completed",
    params: { threadId: "t1", turn: { ...turn, status: "completed" } },
  });
  patch("t1", "+cached too late");
  assert.match(stream.live[0].Files[0].Diff, /final/);
  stream.close();
});

test("background-terminal refresh clears only the thread reported unloaded", async () => {
  const root = { id: "t1", cwd: "/repo", status: { type: "idle" }, turns: [] };
  const child = { ...root, id: "t2", parentThreadId: root.id };
  let refusal;
  const machine = fakeMachine({
    "thread/resume": () => ({ thread: root }),
    "thread/subtree/list": () => ({ data: [root, child] }),
    "thread/backgroundTerminals/list": ({ threadId }) => {
      if (threadId === child.id && refusal) throw refusal;
      return { data: [{ processId: `process-${threadId}` }] };
    },
  });
  const stream = new Stream();
  stream.connect(root.id, machine);
  await new Promise(setImmediate);
  const processIds = () => stream.processes.map(({ processId }) => processId);
  assert.deepEqual(processIds(), ["process-t1", "process-t2"]);

  const refreshChild = async () => {
    machine.emitNotification({
      method: "thread/backgroundTerminals/changed",
      params: { threadId: child.id },
    });
    await new Promise(setImmediate);
  };
  const missingThread = (threadId) => {
    const message = "That thread has gone away.";
    return new TransportError(message, "refused", undefined, {
      code: -32600,
      message,
      data: { reason: "threadNotLoaded", threadId },
    });
  };

  refusal = new TransportError(`thread not found: ${child.id}`, "refused");
  await refreshChild();
  assert.deepEqual(processIds(), ["process-t1", "process-t2"]);

  refusal = missingThread(root.id);
  await refreshChild();
  assert.deepEqual(processIds(), ["process-t1", "process-t2"]);

  refusal = missingThread(child.id);
  await refreshChild();
  assert.deepEqual(processIds(), ["process-t1"]);
  stream.close();
});

test("one terminal change refreshes both warm family views with one read", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const root = { id: "root", cwd: "/repo", status: { type: "idle" }, turns: [] };
  const child = { ...root, id: "child", parentThreadId: root.id };
  let terminals = [];
  const machine = fakeMachine({
    "thread/resume": ({ threadId }) => ({ thread: threadId === root.id ? root : child }),
    "thread/subtree/list": () => ({ data: [root, child] }),
    "thread/backgroundTerminals/list": ({ threadId }) => ({
      data: threadId === child.id ? terminals : [],
    }),
  });
  const threads = new ThreadStreams();
  threads.connect(root.id, machine);
  const rootView = threads.current;
  await rootView.refresh();
  threads.connect(child.id, machine);
  const childView = threads.current;
  await childView.refresh();
  await new Promise(setImmediate);
  const before = machine.requests.length;

  terminals = [{ processId: "live" }];
  machine.emitNotification({
    method: "thread/backgroundTerminals/changed",
    params: { threadId: child.id },
  });
  await new Promise(setImmediate);

  assert.deepEqual(machine.requests.slice(before), [
    { method: "thread/backgroundTerminals/list", params: { threadId: child.id } },
  ]);
  assert.deepEqual(rootView.processes, [{ processId: "live", threadId: child.id }]);
  assert.deepEqual(childView.processes, rootView.processes);
});

test("saved edits page, retain exact caller provenance, and discard stale pages", async () => {
  const root = { id: "t1", cwd: "/repo", status: { type: "idle" }, turns: [] };
  const child = {
    ...root,
    id: "t2",
    parentThreadId: "t1",
    agentNickname: "Pasteur",
    source: {
      subAgent: {
        thread_spawn: {
          parent_thread_id: "t1",
          depth: 1,
          agent_path: "/root/worker",
          agent_nickname: "Pasteur",
          agent_role: "worker",
        },
      },
    },
  };
  const edit = {
    changeId: "apple1",
    authorThreadId: "t2",
    threadId: "t2",
    sourceKind: "MchangesApply",
    sourceLabel: "mchanges apply",
  };
  const workerFile = {
    path: "shared.txt",
    absolutePath: "/repo/shared.txt",
    changeIds: ["apple1"],
    status: "M",
    unifiedDiff: "@@ -1 +1 @@\n-old\n+new\n",
    additions: 1,
    deletions: 1,
  };
  const historicalFile = {
    ...workerFile,
    absolutePath: "/session-tmp/result.txt",
    changeIds: [],
    scope: "ephemeral",
  };
  const page = {
    files: [workerFile],
    workspace: "/repo",
    changes: [edit],
    fileCount: 2,
    nextCursor: "23:1",
    totalAdditions: 2,
    totalDeletions: 1,
    callers: [{ threadId: "t2", fileCount: 1, additions: 1, deletions: 1 }],
  };
  let next;
  const machine = fakeMachine({
    "thread/resume": ({ threadId }) => ({ thread: threadId === root.id ? root : child }),
    "thread/subtree/list": () => ({ data: [root, child] }),
    "thread/changes/read": ({ callerThreadId, cursor }) => {
      if (cursor) return new Promise((resolve) => (next = resolve));
      if (callerThreadId === "t2")
        return { ...page, fileCount: 1, totalAdditions: 1, nextCursor: null };
      return page;
    },
  });
  const stream = new Stream();
  stream.connect(root.id, machine);
  await stream.refresh();
  assert.deepEqual(stream.review.files[0].origins, [
    { Change: "apple1", Caller: "/root/worker", Source: "mchanges apply" },
  ]);
  assert.equal(stream.label("t2"), "worker");
  assert.equal(stream.label("/root/agent_a"), "agent_a");
  assert.deepEqual(stream.reviewOverview.callers[0].counts, { Added: 1, Removed: 1 });
  assert.deepEqual(stream.reviewOverview.counts.Callers, { t2: { Added: 1, Removed: 1 } });
  let pending = stream.moreChanges();
  next({ ...page, files: [historicalFile], nextCursor: null });
  await pending;
  assert.deepEqual(
    stream.review.files.map((file) => file.path),
    ["/repo/shared.txt", "/session-tmp/result.txt"],
  );
  await stream.refresh();
  pending = stream.moreChanges();
  stream.selectChangeCaller("t2");
  next({ ...page, files: [historicalFile], nextCursor: null });
  await pending;
  assert.equal(stream.reviewCaller, "t2");
  assert.equal(stream.review.fileCount, 1);
  assert.equal(stream.review.files.length, 1);
  assert.ok(
    machine.requests.some(
      ({ method, params }) =>
        method === "thread/changes/read" &&
        params.threadId === "t1" &&
        params.cursor === "23:1" &&
        params.limit === 20,
    ),
  );
  const reviewRequests = machine.requests
    .filter(({ method, params }) => method === "thread/changes/read" && !params.callerCountsOnly)
    .map(({ params }) => params);
  assert.ok(reviewRequests.some(({ callerThreadId }) => callerThreadId === "t2"));
  assert.ok(reviewRequests.some(({ callerThreadId, limit }) => !callerThreadId && limit === 1));
  assert.ok(
    reviewRequests.every(
      ({ includeExternal, includeEphemeral }) => includeExternal && includeEphemeral,
    ),
  );
  stream.close();
});

test("patch updates withdraw, reopen and settle completed previews", async () => {
  const main = { id: "t1", cwd: "/repo", status: { type: "idle" }, turns: [] };
  const turn = { id: "turn-1", status: "inProgress", items: [] };
  const request = { threadId: main.id, turnId: turn.id, itemId: "external" };
  const machine = fakeMachine({
    "thread/resume": () => ({ thread: main }),
    "thread/subtree/list": () => ({ data: [main] }),
    "thread/changes/read": ({ itemId, includeExternal }) =>
      itemId === request.itemId && includeExternal
        ? {
            changes: [request],
            files: [
              {
                path: "/outside/note",
                scope: "external",
                changeIds: ["amber1"],
                status: "A",
                unifiedDiff: "@@ -0,0 +1 @@\n+saved\n",
                additions: 1,
                deletions: 0,
              },
            ],
          }
        : { changes: [], files: [] },
  });
  const stream = new Stream();
  stream.connect(main.id, machine);
  await stream.refresh();
  machine.emitNotification({ method: "turn/started", params: { threadId: main.id, turn } });
  const patch = (diff, complete) =>
    machine.emitNotification({
      method: "item/fileChange/patchUpdated",
      params: {
        ...request,
        complete,
        changes: diff ? [{ path: "/outside/note", kind: { type: "add" }, diff }] : [],
      },
    });
  patch("completed only", true);
  assert.deepEqual(stream.live, []);
  patch("start");
  assert.equal(stream.live[0].Files[0].Path, "/outside/note");
  patch("");
  patch("late completion", true);
  assert.equal(stream.live[0].Withdrawn, true);
  assert.deepEqual(stream.live[0].Files, []);
  patch("new draft");
  assert.match(stream.live[0].Files[0].Diff, /new draft/);
  patch("note", true);
  patch("repeated", true);
  patch("late draft");
  assert.equal(stream.live[0].Complete, true);
  assert.match(stream.live[0].Files[0].Diff, /note/);

  machine.emitNotification({
    method: "item/completed",
    params: {
      threadId: main.id,
      turnId: turn.id,
      item: {
        id: request.itemId,
        type: "commandExecution",
        status: "completed",
        command: "update-notes",
      },
    },
  });
  await new Promise(setImmediate);
  assert.equal(stream.live[0].SavedPath, "/outside/note");
  assert.match(stream.live[0].Files[0].Diff, /note/);
  patch("", true);
  assert.equal(stream.live[0].Withdrawn, true);
  await stream.close();
});

test("a turn or item ending without a completed patch discards only its own drafts", async () => {
  const main = { id: "root", cwd: "/repo", status: { type: "idle" }, turns: [] };
  const child = { ...main, id: "child", parentThreadId: main.id };
  const machine = fakeMachine({
    "thread/resume": ({ threadId }) => ({ thread: threadId === main.id ? main : child }),
    "thread/subtree/list": () => ({ data: [main, child] }),
    "thread/changes/read": () => ({ changes: [], files: [] }),
  });
  const root = new Stream();
  const selectedChild = new Stream();
  root.connect(main.id, machine);
  selectedChild.connect(child.id, machine);
  await Promise.all([root.refresh(), selectedChild.refresh()]);
  const turn = { id: "same-turn", status: "inProgress", items: [] };
  const emit = (method, threadId, params) =>
    machine.emitNotification({ method, params: { threadId, ...params } });
  const patch = (threadId, turnId = turn.id, diff = threadId) =>
    emit("item/fileChange/patchUpdated", threadId, {
      turnId,
      itemId: "same-call",
      changes: [{ path: "file", kind: { type: "add" }, diff }],
    });
  for (const { id } of [main, child]) {
    emit("turn/started", id, { turn });
    patch(id);
  }
  assert.deepEqual(
    root.live.map((edit) => edit.Thread),
    [main.id, child.id],
  );
  assert.deepEqual(
    selectedChild.live.map((edit) => edit.Thread),
    [child.id],
  );
  emit("item/completed", main.id, {
    turnId: turn.id,
    item: { type: "fileChange", id: "same-call", status: "completed", changes: [] },
  });
  patch(child.id, turn.id, "still growing");
  assert.deepEqual(
    root.live.map((edit) => edit.Thread),
    [child.id],
  );
  assert.match(root.live[0].Files[0].Diff, /still growing/);
  assert.equal(root.live[0].Complete, undefined);
  emit("error", child.id, { turnId: turn.id, willRetry: true, error: { message: "Retry" } });
  assert.deepEqual(root.live, []);
  assert.deepEqual(selectedChild.live, []);
  patch(child.id);
  emit("turn/completed", child.id, { turn: { ...turn, status: "failed" } });
  assert.deepEqual(root.live, []);
  assert.deepEqual(selectedChild.live, []);
  const next = { ...turn, id: "next" };
  emit("turn/started", main.id, { turn: next });
  patch(main.id, next.id);
  emit("turn/started", main.id, { turn: { ...next, id: "later" } });
  patch(main.id, next.id);
  assert.deepEqual(root.live, []);
  patch(main.id, "later");
  assert.deepEqual(
    root.live.map((edit) => edit.Thread),
    [main.id],
  );
  machine.emitOpen();
  assert.deepEqual(root.live, []);
  await Promise.all([root.close(), selectedChild.close()]);
});

test("filesystem receipt markers show completed paths and load their capture on demand", async () => {
  const main = { id: "t1", cwd: "/repo", status: { type: "idle" }, turns: [] };
  const retained = [
    {
      itemId: "external",
      turnId: "restored-turn",
      path: "/home/agent/.local/state/agent-work/result",
      scope: "external",
    },
    {
      itemId: "ephemeral",
      turnId: "live-turn",
      path: "/session-tmp/result",
      scope: "ephemeral",
    },
  ].map((file) => ({
    ...file,
    item: { id: file.itemId, type: "fileChange", status: "completed", changes: [] },
  }));
  const machine = fakeMachine({
    "thread/resume": () => ({
      thread: main,
      initialTurnsPage: {
        data: [{ id: "restored-turn", status: "completed", items: [retained[0].item] }],
      },
    }),
    "thread/subtree/list": () => ({ data: [main] }),
    "thread/changes/read": ({ itemId, receiptItemIds, includeExternal, includeEphemeral }) => {
      const files = retained.filter(
        (file) =>
          (!itemId || file.itemId === itemId) &&
          (!receiptItemIds || receiptItemIds.includes(file.itemId)) &&
          (file.scope === "external" ? includeExternal : includeEphemeral),
      );
      return {
        workspace: main.cwd,
        changes: files.map(({ itemId: capturedId, turnId }) => ({
          threadId: main.id,
          turnId,
          itemId: capturedId,
          changeId: capturedId,
        })),
        files: files.map((file) => ({
          ...file,
          absolutePath: file.path,
          status: "A",
          changeIds: [file.itemId],
          unifiedDiff: receiptItemIds
            ? ""
            : itemId
              ? "@@ -0,0 +1 @@\n+result\n"
              : "@@ -0,0 +1 @@\n+net\n",
          additions: 1,
          deletions: 0,
        })),
        fileCount: files.length,
        filePaths: files.map((file) => file.path),
        totalAdditions: files.length,
        totalDeletions: 0,
        nextCursor: null,
      };
    },
  });
  const stream = new Stream();
  stream.connect(main.id, machine);
  await stream.refresh();
  const rows = () =>
    stream.transcriptEntries.map(({ seq }) =>
      stream.entry(seq)?.values?.map(({ path, verb, label, effect }) => ({
        path,
        verb,
        label,
        effect,
      })),
    );
  const expected = retained.map(({ path }) => [
    { path, verb: "Create", label: "+1 −0", effect: undefined },
  ]);
  assert.deepEqual(rows(), expected.slice(0, 1));

  machine.emitNotification({
    method: "item/completed",
    params: { threadId: main.id, turnId: "live-turn", item: retained[1].item },
  });
  await new Promise(setImmediate);
  assert.deepEqual(rows(), expected);
  assert.deepEqual(
    stream.review?.files.map(({ path }) => path),
    retained.map(({ path }) => path),
  );

  const detailReads = () => machine.requests.filter(({ params }) => params?.itemId);
  assert.equal(detailReads().length, 0);
  const detail = await stream.readEditDetails("ephemeral", new AbortController().signal);
  assert.deepEqual(
    detail.files.map(({ Path, Diff }) => [Path, Diff]),
    [["/session-tmp/result", "@@ -0,0 +1 @@\n+result\n"]],
  );
  assert.equal(detailReads().length, 1);
  stream.close();
});

const timedCommand = (id, startedAtMs, completedAtMs) => ({
  id,
  type: "commandExecution",
  command: id,
  status: "completed",
  exitCode: 0,
  startedAtMs,
  completedAtMs,
});

test("overlapping command receipts yield to the exact explicit edit across live and restored items", async () => {
  const fmt = timedCommand("fmt", 1, 18);
  const check = { ...timedCommand("check", 2, 16), status: "failed", exitCode: 1 };
  const later = timedCommand("later", 20, 40);
  const other = timedCommand("other", 3, 19);
  const edit = {
    id: "write",
    type: "fileChange",
    changes: [],
    status: "completed",
    startedAtMs: 8,
    // The journal published the edit after both observers exited and
    // during a later command that made the same transition independently.
    completedAtMs: 25,
  };
  const turn = { id: "turn", status: "completed", items: [fmt, later, other] };
  const machine = fakeMachine({
    "thread/resume": () => resumedThread("thread", { data: [turn] }),
    "thread/subtree/list": () => ({ data: [] }),
    "thread/changes/read": ({ receiptItemIds: ids = [] }) => ({
      changes: ids.map((itemId, sequence) => ({
        changeId: itemId,
        itemId,
        sequence,
        turnId: turn.id,
        threadId: "thread",
        workspace: "/repo",
      })),
      files: ids.map((id) => ({
        path: "acp.ts",
        absolutePath: "/repo/acp.ts",
        changeIds: [id],
        status: "M",
        additions: 1,
        deletions: 1,
        catalogState: { before: "a", after: id === "other" ? "c" : "b" },
      })),
    }),
  });
  const stream = new Stream();
  stream.connect("thread", machine);
  await stream.refresh();
  const complete = async (item) => {
    machine.emitNotification({
      method: "item/completed",
      params: { threadId: "thread", turnId: turn.id, item },
    });
    await new Promise(setImmediate);
  };
  const files = () =>
    stream.transcriptEntries.flatMap(({ seq, itemId }) =>
      stream
        .entry(seq)
        .values.filter((v) => v.path)
        .map((v) => [itemId, v.observers ?? []]),
    );
  await complete(check);
  assert.deepEqual(files(), [
    ["fmt", ["check"]],
    ["later", []],
    ["other", []],
  ]);
  await complete(edit);
  assert.deepEqual(files(), [
    ["later", []],
    ["other", []],
    ["write", []],
  ]);
  const owner = stream.transcriptEntries.find((row) => row.itemId === "other");
  assert.deepEqual(stream.entry(owner.seq).values.at(-1).capture, {
    itemId: "other",
    path: "/repo/acp.ts",
  });
  await stream.close();
});

test("edit receipts follow visible transcript pages and publish before the final capture page", async () => {
  const [older, recent, paged, live] = ["older", "recent", "paged", "live"].map((id) => ({
    id,
    type: "commandExecution",
    command: "make",
    status: "completed",
  }));
  const question = "Any caveats?";
  const savedReply = JSON.stringify({
    questionItemId: '["request_user_input_async","previous-item-id",0]',
    question,
    answer: "Beta workspace only.",
  });
  const earlierTurn = {
    id: "earlier-turn",
    status: "completed",
    items: [
      {
        id: "question",
        type: "agentMessage",
        delivery: "async",
        text: question,
        questions: [{ id: "q1", question, options: null }],
      },
      paged,
    ],
  };
  const turn = {
    id: "turn",
    status: "completed",
    items: [
      older,
      ...Array.from({ length: 38 }, (_, i) => ({
        id: `m${i}`,
        type: "agentMessage",
        text: "filler",
      })),
      {
        id: "reply",
        type: "userMessage",
        content: [
          {
            type: "text",
            text: `<send_user_message_question_reply>${savedReply}</send_user_message_question_reply>`,
          },
        ],
      },
      recent,
    ],
  };
  const threadId = "receipts";
  const continuation = Promise.withResolvers();
  const page = (itemId, path, sequence, nextCursor) => ({
    nextCursor,
    changes: [
      {
        threadId,
        turnId: itemId === paged.id ? earlierTurn.id : turn.id,
        itemId,
        changeId: path,
        sequence,
      },
    ],
    files: [
      { path, status: "A", changeIds: [path], scope: "workspace", additions: 2, deletions: 0 },
    ],
  });
  const machine = fakeMachine({
    "thread/resume": () => resumedThread(threadId, { data: [turn], nextCursor: "earlier" }),
    "thread/turns/list": () => ({ data: [earlierTurn] }),
    "thread/subtree/list": () => ({ data: [] }),
    "thread/changes/read": ({ receiptItemIds, cursor, includeExternal, includeEphemeral }) => {
      if (!receiptItemIds) return { files: [], changes: [] };
      assert.equal(includeExternal, true);
      assert.equal(includeEphemeral, true);
      assert.equal(receiptItemIds.length, 1);
      const [itemId] = receiptItemIds;
      if (cursor) return continuation.promise;
      const result = page(itemId, `${itemId}.txt`, 2, itemId === recent.id ? "2:1" : undefined);
      if (itemId === live.id) {
        result.files[0].scope = "external";
        result.files[0].absolutePath = "/outside/live.txt";
        result.files.push({
          ...result.files[0],
          absolutePath: "/tmp/scratch",
          scope: "ephemeral",
        });
      }
      return result;
    },
  });
  const stream = new Stream();
  stream.connect(threadId, machine);
  await stream.refresh();
  const paths = (itemId) => {
    const seed = stream.transcriptEntries.find((entry) => entry.itemId === itemId);
    return (
      seed &&
      stream
        .entry(seed.seq)
        .values.filter((value) => value.effect)
        .map((value) => value.path)
    );
  };
  const requested = () =>
    machine.requests.map(({ params }) => params?.receiptItemIds).filter(Boolean);
  assert.deepEqual(requested(), [[recent.id], [recent.id]]);
  assert.deepEqual(paths(recent.id), ["recent.txt"]);
  continuation.resolve(page(recent.id, "first.txt", 1));
  assert.equal(await stream.earlier(), true);
  await new Promise(setImmediate);
  assert.deepEqual(paths(recent.id), ["first.txt", "recent.txt"]);
  assert.deepEqual(paths(older.id), ["older.txt"]);
  assert.equal(
    stream.transcriptEntries.some(({ itemId }) => itemId === "reply"),
    true,
  );
  assert.equal(await stream.earlier(), true);
  await new Promise(setImmediate);
  assert.equal(
    stream.transcriptEntries.some(({ itemId, kind }) => itemId === "reply" && kind === "question"),
    false,
  );
  const resolvedAnchor = stream.transcriptEntries.find(({ itemId }) => itemId === "reply");
  assert.equal(resolvedAnchor?.kind, "question_reply");
  assert.equal(resolvedAnchor?.questionReply?.targetItemId, "question");
  assert.deepEqual(paths(paged.id), ["paged.txt"]);
  machine.emitNotification({
    method: "item/completed",
    params: { threadId, turnId: turn.id, item: live },
  });
  await new Promise(setImmediate);
  const liveSeq = stream.transcriptEntries.find((entry) => entry.itemId === live.id).seq;
  assert.deepEqual(
    stream
      .entry(liveSeq)
      .values.filter((value) => value.effect)
      .map(({ verb, path, label }) => ({
        verb,
        path,
        label,
      })),
    [
      { verb: "Create", path: "/outside/live.txt", label: "+2 −0" },
      { verb: "Create", path: "/tmp/scratch", label: "+2 −0" },
    ],
  );
  assert.deepEqual(requested(), [[recent.id], [recent.id], [older.id], [paged.id], [live.id]]);
  stream.close();
});

test("itemToEntry maps commandExecution with bash lang and fileChange as per-file op rows", () => {
  const cmdEntry = itemToEntry(
    {
      id: "c1",
      type: "commandExecution",
      command: "/bin/bash -lc 'git diff --stat'",
      display: { script: "git diff --stat", segments: [], effectiveCwd: null },
      cwd: "/repo",
      status: "completed",
      exitCode: 0,
      durationMs: 42,
      aggregatedOutput: "a.ts | 2 +-\n",
    },
    1,
    "turn-1",
    "/root",
  );
  assert.equal(cmdEntry.kind, "tool");
  assert.equal(cmdEntry.values?.[0]?.kind, "op");
  assert.equal(cmdEntry.values?.[0]?.verb, "Ran");
  assert.equal(cmdEntry.values?.[0]?.lang, "bash");
  assert.equal(cmdEntry.values?.[0]?.code, "git diff --stat");

  const editEntry = itemToEntry(
    {
      id: "f1",
      type: "fileChange",
      status: "completed",
      changes: [
        { path: "a.ts", kind: { type: "add" }, diff: "+line1\n+line2\n" },
        {
          path: "b.ts",
          kind: { type: "update", move_path: "c.ts" },
          diff: "@@ -1 +1 @@\n-old\n+new\n",
        },
        { path: "d.ts", kind: { type: "delete" }, diff: "-gone\n" },
      ],
    },
    2,
    "turn-1",
    "/root",
  );
  assert.equal(editEntry.values?.length, 3);
  assert.equal(editEntry.values?.[0]?.verb, "Create");
  assert.equal(editEntry.values?.[0]?.label, "+2 −0");
  assert.equal(editEntry.values?.[0]?.lang, "diff");
  assert.equal(editEntry.values?.[1]?.verb, "Move");
  assert.equal(editEntry.values?.[1]?.path, "b.ts => c.ts");
  assert.equal(editEntry.values?.[1]?.label, "+1 −1");
  assert.equal(editEntry.values?.[2]?.verb, "Delete");
  assert.equal(editEntry.values?.[2]?.label, "+0 −1");
});

test("turn/completed with summary itemsView preserves existing turn items and tracks cost & TPS", async () => {
  const machine = fakeMachine({
    "thread/resume": () => ({
      thread: {
        id: "t-summary",
        preview: "hi",
        cwd: "/repo",
        createdAt: 1700000000,
        status: { type: "idle" },
        turns: [],
      },
      model: "gpt-6.2-sol",
      reasoningEffort: "medium",
      serviceTier: null,
    }),
    "thread/subtree/list": () => ({ data: [] }),
    "thread/changes/read": () => ({
      threadId: "t-summary",
      workspace: "/repo",
      totalAdditions: 0,
      totalDeletions: 0,
      changes: [],
      files: [],
    }),
  });
  const s = new Stream();
  s.connect("t-summary", machine);
  await new Promise((r) => setTimeout(r, 15));

  machine.emitNotification({
    method: "turn/started",
    params: {
      threadId: "t-summary",
      turn: { id: "turn-1", status: "inProgress", items: [], itemsView: "full", error: null },
    },
  });
  machine.emitNotification({
    method: "item/completed",
    params: {
      threadId: "t-summary",
      turnId: "turn-1",
      item: { id: "u1", type: "userMessage", content: [{ type: "text", text: "Run pwd" }] },
    },
  });
  machine.emitNotification({
    method: "item/completed",
    params: {
      threadId: "t-summary",
      turnId: "turn-1",
      item: {
        id: "c1",
        type: "commandExecution",
        command: "/bin/bash -lc pwd",
        display: { script: "pwd", segments: [], effectiveCwd: null },
        cwd: "/repo",
        status: "completed",
        exitCode: 0,
        aggregatedOutput: "/repo\n",
      },
    },
  });
  await new Promise((r) => setTimeout(r, 10));
  machine.emitNotification({
    method: "thread/tokenUsage/updated",
    params: {
      threadId: "t-summary",
      tokenUsage: {
        total: {
          totalTokens: 1500,
          inputTokens: 1000,
          cachedInputTokens: 200,
          cacheWriteInputTokens: 0,
          outputTokens: 500,
          reasoningOutputTokens: 0,
        },
        last: {
          totalTokens: 1500,
          inputTokens: 1000,
          cachedInputTokens: 200,
          cacheWriteInputTokens: 0,
          outputTokens: 500,
          reasoningOutputTokens: 0,
        },
        modelContextWindow: 272000,
        estimatedCostUsd: 0.00662,
        costPartial: false,
        outputTokensPerSecond: 42.5,
        workDurationMs: 1200,
        roundtrips: 2,
      },
    },
  });
  machine.emitNotification({
    method: "turn/completed",
    params: {
      threadId: "t-summary",
      turn: {
        id: "turn-1",
        status: "completed",
        itemsView: "summary",
        items: [{ id: "a1", type: "agentMessage", text: "Done." }],
        durationMs: 1200,
        error: null,
      },
    },
  });

  assert.equal(s.main.order.length, 3);
  assert.equal(s.main.entries[s.main.order[0]].kind, "user");
  assert.equal(s.main.entries[s.main.order[1]].kind, "tool");
  assert.equal(s.main.entries[s.main.order[2]].kind, "assistant");

  machine.emitNotification({
    method: "thread/skills/updated",
    params: { threadId: "t-summary", names: ["terminal", "codex", "terminal"] },
  });
  machine.emitNotification({
    method: "thread/skills/updated",
    params: { threadId: "other-thread", names: ["other"] },
  });
  const root = s.roster.agents[0];
  assert.deepEqual(root.skills, ["terminal", "codex"]);
  assert.equal(root.cost, 0.00662);
  assert.equal(root.costPartial, false);
  assert.equal(root.tps, 42.5);
  assert.equal(root.work, 1200);
  assert.equal(root.roundtrips, 2);
  s.close();
});

test("native spawns and unopened descendants join the live roster without reconnecting", async () => {
  const root = { id: "root", cwd: "/repo", status: { type: "active", activeFlags: [] }, turns: [] };
  const child = (id, parentThreadId = root.id) => ({ ...root, id, parentThreadId });
  const children = ["fleet", "worker", "proof", "review"].map((id) => child(id));
  const burst = Promise.withResolvers();
  const nested = Promise.withResolvers();
  const snapshots = [
    { data: [root] },
    burst.promise,
    { data: [root, ...children] },
    nested.promise,
  ];
  const machine = fakeMachine({
    "thread/resume": () => ({ thread: root }),
    "thread/subtree/list": () => snapshots.shift(),
  });
  const stream = new Stream();
  const ids = () => stream.roster.agents.map((agent) => agent.thread);
  const reads = () => machine.requests.filter((r) => r.method === "thread/subtree/list").length;
  const activity = (threadId, action, rootThreadId = root.id) =>
    machine.emitNotification({
      method: "thread/activity/updated",
      params: { rootThreadId, threadId, activity: action },
    });
  stream.connect(root.id, machine);
  await new Promise(setImmediate);
  assert.deepEqual(ids(), ["root"]);
  for (const { id } of children) {
    const item = {
      type: "subAgentActivity",
      kind: "started",
      id: "spawn-" + id,
      agentThreadId: id,
      agentPath: "/root/" + id,
    };
    for (const method of ["item/started", "item/completed"]) {
      machine.emitNotification({ method, params: { threadId: root.id, turnId: "turn", item } });
    }
  }
  assert.equal(stream.main.order.length, 4);
  assert.equal(reads(), 2);
  activity("worker", "Reading files");
  burst.resolve({ data: [root, children[0]] });
  await new Promise(setImmediate);
  assert.equal(reads(), 3);
  assert.deepEqual(ids(), ["root", "fleet", "worker", "proof", "review"]);
  assert.equal(stream.byName.get("worker").activity, "Reading files");

  activity("stranger", "Writing", "elsewhere");
  activity("proof", "Waiting for model response");
  assert.equal(stream.byName.get("proof").activity, "Waiting for model response");
  assert.equal(reads(), 3);
  activity("nested", "Writing");
  activity("nested", null);
  assert.equal(ids().length, 5);
  nested.resolve({
    data: [root, ...children, { ...child("nested", "proof"), extra: { activity: "Thinking" } }],
  });
  await new Promise(setImmediate);
  assert.equal(reads(), 4);
  assert.deepEqual(ids(), ["root", "fleet", "worker", "proof", "review", "nested"]);
  assert.equal(stream.byName.get("nested").activity, null);
});

test("a newly started thread discovers agents and ignores a stale subtree after reconnect", async () => {
  const root = { id: "root", cwd: "/repo", status: { type: "active", activeFlags: [] }, turns: [] };
  const worker = { ...root, id: "worker", parentThreadId: root.id };
  const stale = Promise.withResolvers();
  const snapshots = [stale.promise, { data: [root, worker] }];
  const machine = fakeMachine({
    "thread/resume": () => ({ thread: root }),
    "thread/subtree/list": () => snapshots.shift(),
  });
  const stream = new Stream();
  stream.connect(root.id, machine, { started: { thread: root } });
  machine.emitNotification({
    method: "thread/activity/updated",
    params: { rootThreadId: root.id, threadId: worker.id, activity: "Writing" },
  });
  assert.equal(snapshots.length, 1);
  machine.emitOpen();
  await new Promise(setImmediate);
  stale.resolve({ data: [root] });
  await new Promise(setImmediate);
  assert.deepEqual(stream.family.threads, ["root", "worker"]);
});

test("Stream tracks child agent metrics/activity, supports earlier() paging, and normalizes image resource identity", async () => {
  const sha = "a".repeat(64);
  const machine = fakeMachine({
    "thread/resume": (params) => {
      assert.deepEqual(params, {
        threadId: "t-root",
        excludeTurns: true,
        initialTurnsPage: { sortDirection: "desc", limit: 5, itemsView: "full" },
      });
      return {
        thread: {
          id: "t-root",
          preview: "hi",
          cwd: "/repo",
          createdAt: 1700000000,
          status: { type: "idle" },
          turns: [],
        },
        model: "gpt-6.2-sol",
        turnsBackwardsCursor: "cursor-overridden-by-initial-page",
        initialTurnsPage: {
          data: [
            {
              id: "turn-2",
              status: "completed",
              itemsView: "full",
              items: [{ id: "a2", type: "agentMessage", text: "Newer turn" }],
              error: null,
            },
          ],
          nextCursor: "cursor-1",
          backwardsCursor: "reverse-cursor",
        },
      };
    },
    "thread/subtree/list": () => ({
      data: [
        { id: "t-root", cwd: "/repo", status: { type: "idle" }, turns: [] },
        {
          id: "t-worker",
          parentThreadId: "t-root",
          agentNickname: "worker",
          agentRole: "explorer",
          extra: { activity: "Reading 1 file" },
          cwd: "/repo",
          status: { type: "active", activeFlags: [] },
          turns: [],
        },
      ],
    }),
    "thread/turns/list": ({ cursor, limit }) => {
      assert.equal(cursor, "cursor-1");
      assert.equal(limit, 20);
      return {
        data: [
          {
            id: "turn-1",
            status: "completed",
            itemsView: "full",
            items: [{ id: "a1", type: "agentMessage", text: "Older turn" }],
            error: null,
          },
        ],
        nextCursor: null,
        backwardsCursor: "another-reverse-cursor",
      };
    },
    "thread/changes/read": ({ callerCountsOnly }) => ({
      callers: callerCountsOnly ? [{ threadId: "t-worker", additions: 7, deletions: 2 }] : [],
      threadId: "t-root",
      workspace: "/repo",
      totalAdditions: 0,
      totalDeletions: 0,
      changes: [],
      files: [],
    }),
    image: () => new Blob(["ok"]),
  });

  const s = new Stream();
  s.connect("t-root", machine);
  await new Promise((r) => setTimeout(r, 15));

  assert.equal(s.hasEarlier, true);
  assert.equal(await s.earlier(), true);
  assert.equal(s.hasEarlier, false);
  assert.equal(s.main.order.length, 2);
  assert.equal(s.main.entries[s.main.order[0]].text, "Older turn");
  assert.equal(s.main.entries[s.main.order[1]].text, "Newer turn");

  machine.emitNotification({
    method: "item/started",
    params: {
      threadId: "t-worker",
      turnId: "child-turn-1",
      item: { id: "hook", type: "hookPrompt", fragments: [{ text: "Hook instruction" }] },
    },
  });
  assert.equal(
    s.roster.agents.find((row) => row.thread === "t-worker")?.activity,
    "Reading 1 file",
  );
  machine.emitNotification({
    method: "thread/tokenUsage/updated",
    params: {
      threadId: "t-worker",
      tokenUsage: {
        total: {
          totalTokens: 500,
          inputTokens: 400,
          cachedInputTokens: 0,
          cacheWriteInputTokens: 0,
          outputTokens: 100,
          reasoningOutputTokens: 0,
        },
        last: {
          totalTokens: 500,
          inputTokens: 400,
          cachedInputTokens: 0,
          cacheWriteInputTokens: 0,
          outputTokens: 100,
          reasoningOutputTokens: 0,
        },
        modelContextWindow: 128000,
        estimatedCostUsd: 0.012,
        costPartial: true,
        outputTokensPerSecond: 33.3,
        workDurationMs: 3000,
        roundtrips: 1,
      },
    },
  });
  machine.emitNotification({
    method: "item/started",
    params: {
      threadId: "t-worker",
      turnId: "child-turn-1",
      item: {
        id: "child-cmd",
        type: "commandExecution",
        command: "/bin/bash -lc 'rg foo'",
        display: { script: "rg foo", segments: [], effectiveCwd: null },
        cwd: "/repo",
        status: "inProgress",
        exitCode: null,
      },
    },
  });
  const worker = s.roster.agents.find((a) => a.thread === "t-worker");
  assert.equal(worker?.cost, 0.012);
  assert.equal(worker?.costPartial, true);
  assert.equal(worker?.tps, 33.3);
  assert.equal(worker?.activity, "Reading 1 file");
  const countReads = () =>
    machine.requests.filter((r) => r.method === "thread/changes/read" && r.params.callerCountsOnly)
      .length;
  assert.equal(countReads(), 1);
  await s.refresh();
  assert.equal(countReads(), 1, "refreshing the same family must not recompose its counts");
  machine.emitNotification({
    method: "thread/activity/updated",
    params: {
      rootThreadId: "t-root",
      threadId: "t-worker",
      activity: "Spawning parser",
    },
  });
  assert.equal(
    s.roster.agents.find((row) => row.thread === "t-worker")?.activity,
    "Spawning parser",
  );
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(countReads(), 1);
  assert.deepEqual(s.rosterLines["t-worker"], { Added: 7, Removed: 2 });

  // Raw paths/URLs are omitted from body.image so http_resources matches by itemId + index;
  // SHA-256 hex identities pass through verbatim.
  const ac = new AbortController();
  await s.image({ itemId: "img-1", seq: 1, agent: "/root" }, 0, "/repo/shot.png", ac.signal);
  await s.image({ itemId: "img-2", seq: 2, agent: "/root" }, 0, sha, ac.signal);
  const imageReqs = machine.requests.filter((r) => r.kind === "image");
  assert.equal(imageReqs[0].params.body.image, "");
  assert.equal(imageReqs[1].params.body.image, sha);
  machine.emitOpen();
  await new Promise(setImmediate);
  assert.equal(countReads(), 2, "reconnect must catch captures missed while detached");
  s.close();
});

test("ThreadControl handles slash commands locally instead of forwarding to turn/start", async () => {
  const machine = fakeMachine();
  const control = new ThreadControl();
  control.connect("t-slash", machine);
  await control.reviewHooks(true);

  assert.equal(await control.sendInput("/compact", []), undefined);
  assert.equal(await control.sendInput("/compact", [], { queue: true }), undefined);
  assert.match(await control.sendInput("/archive", []), /Confirm archive/);
  let scheduled = 0;
  const slashActions = { archive: () => scheduled++ };
  assert.equal(await control.sendInput("/archive", [], { slashActions }), undefined);
  assert.equal(scheduled, 1);
  assert.ok(!machine.requests.some((r) => r.method === "thread/archive"));

  assert.equal(
    machine.requests.some((r) => r.method === "turn/start"),
    false,
  );
  const resets = machine.requests
    .filter((r) => r.method === "thread/compact/start")
    .map((r) => r.params);
  assert.deepEqual(
    resets.map((r) => r.mode),
    ["continueInterrupted", "queue"],
  );
  assert.ok(resets.every((r) => r.contextResetRequestId));
  assert.notEqual(resets[0].contextResetRequestId, resets[1].contextResetRequestId);

  const messages = [
    "/model example",
    "/effort high",
    "/reasoning low",
    "/tier standard",
    "/fast",
    "/rename New Title",
    "/title New Title",
  ];
  for (const text of messages) assert.match(await control.sendInput(text), /^Unknown command /);
  assert.equal(
    machine.requests.some(
      (r) =>
        r.method === "turn/start" ||
        r.method === "thread/settings/update" ||
        r.method === "thread/name/set",
    ),
    false,
  );
  control.release();
});

test("Stream preserves command stepDetails across restored and live rows and indexes Saved Diff paths beyond page 1", async () => {
  const stepDisplay = {
    script: 'mcat "src/my file.go" 1:2 5:8',
    segments: ['mcat "src/my file.go" 1:2 5:8'],
    stepKinds: ["read"],
    stepSubjects: ["src/my file.go 1:2 5:8"],
    stepDetails: [
      {
        type: "reads",
        targets: [{ path: "src/my file.go", ranges: ["1:2", "5:8"] }],
      },
    ],
    effectiveCwd: "/repo/pkg",
  };
  const page1File = {
    path: "src/page1.go",
    absolutePath: "/repo/src/page1.go",
    changeIds: ["c1"],
    movedFrom: null,
    status: "M",
    unifiedDiff: "@@ -1 +1 @@\n-a\n+b\n",
    additions: 1,
    deletions: 1,
    isBinary: false,
    coverageNotes: [],
    scope: "workspace",
  };
  const page2File = {
    path: "pkg/src/my file.go",
    absolutePath: "/repo/pkg/src/my file.go",
    changeIds: ["c2"],
    movedFrom: null,
    status: "M",
    unifiedDiff: "@@ -1 +1 @@\n-old\n+new\n",
    additions: 1,
    deletions: 1,
    isBinary: false,
    coverageNotes: [],
    scope: "workspace",
  };
  const machine = fakeMachine({
    "thread/resume": () => ({
      thread: {
        id: "t-118",
        cwd: "/repo",
        status: { type: "idle" },
        turns: [],
      },
      initialTurnsPage: {
        data: [
          {
            id: "turn-restored",
            status: "completed",
            items: [
              {
                id: "cmd-restored",
                type: "commandExecution",
                command: stepDisplay.script,
                cwd: "/repo",
                status: "completed",
                exitCode: 0,
                display: stepDisplay,
              },
            ],
          },
        ],
        nextCursor: null,
      },
    }),
    "thread/turns/list": () => ({
      data: [
        {
          id: "turn-restored",
          status: "completed",
          items: [
            {
              id: "cmd-restored",
              type: "commandExecution",
              command: stepDisplay.script,
              cwd: "/repo",
              status: "completed",
              exitCode: 0,
              display: stepDisplay,
            },
          ],
        },
      ],
      nextCursor: null,
    }),
    "thread/changes/read": ({ cursor }) => {
      if (cursor === "2:1") {
        return {
          threadId: "t-118",
          workspace: "/repo",
          changes: [],
          files: [page2File],
          filePaths: [],
          fileCount: 2,
          nextCursor: null,
          incomplete: false,
          callers: [],
          totalAdditions: 2,
          totalDeletions: 2,
        };
      }
      return {
        threadId: "t-118",
        workspace: "/repo",
        changes: [],
        files: [page1File],
        filePaths: ["/repo/src/page1.go", "/repo/pkg/src/my file.go"],
        fileCount: 2,
        nextCursor: "2:1",
        incomplete: false,
        callers: [],
        totalAdditions: 2,
        totalDeletions: 2,
      };
    },
  });
  const s = new Stream();
  s.connect("t-118", machine);
  await s.refresh();

  // Restored row keeps structured reads and workdir.
  const restored = s.transcriptEntries.find((e) => e.itemId === "cmd-restored");
  assert.equal(restored?.values?.[0]?.kind, "reads");
  assert.deepEqual(restored?.values?.[0]?.reads, [
    { path: "src/my file.go", ranges: ["1:2", "5:8"] },
  ]);
  assert.equal(restored?.values?.[0]?.workdir, "/repo/pkg");

  // Saved Diff filePaths includes page 2 before paging.
  assert.equal(s.review?.files.length, 1);
  assert.equal(s.reviewCursor, "2:1");
  assert.deepEqual(s.review?.filePaths, ["/repo/src/page1.go", "/repo/pkg/src/my file.go"]);
  assert.deepEqual(s.reviewOverview.filePaths, ["/repo/src/page1.go", "/repo/pkg/src/my file.go"]);

  // Paging loads page 2 so DiffPanel can focus the file beyond page 1.
  await s.moreChanges();
  assert.equal(s.review?.files.length, 2);
  assert.equal(s.review?.files[1]?.path, "/repo/pkg/src/my file.go");
  assert.equal(s.reviewCursor, undefined);

  // Live commandExecution notification produces identical structured search detail.
  machine.emitNotification({
    method: "item/completed",
    params: {
      threadId: "t-118",
      turnId: "turn-live",
      item: {
        id: "cmd-live-search",
        type: "commandExecution",
        command: "rg needle src/page1.go",
        cwd: "/repo",
        status: "completed",
        exitCode: 0,
        display: {
          script: "rg needle src/page1.go",
          segments: ["rg needle src/page1.go"],
          stepKinds: ["search"],
          stepSubjects: ["needle src/page1.go"],
          stepDetails: [{ type: "search", query: "needle", targets: ["src/page1.go"] }],
          effectiveCwd: "/repo",
        },
      },
    },
  });
  const live = s.transcriptEntries.find((e) => e.itemId === "cmd-live-search");
  assert.deepEqual(live?.values?.[0]?.search, {
    query: "needle",
    targets: ["src/page1.go"],
  });
  s.close();
});

function approvalCommand(id, status) {
  return {
    id,
    type: "commandExecution",
    command: "pwd",
    cwd: "/repo",
    commandActions: [],
    status,
  };
}

test("activity rows use pending requests and native approval outcomes, including retained decisions", async () => {
  const threadId = "approval-thread";
  const machine = fakeMachine({
    "thread/resume": () => ({
      thread: {
        id: threadId,
        cwd: "/repo",
        status: { type: "idle" },
        turns: [
          {
            id: "earlier",
            status: "completed",
            items: [
              { ...approvalCommand("retained", "completed"), approval: "approvedForSession" },
              approvalCommand("automatic", "completed"),
            ],
          },
        ],
      },
    }),
  });
  const stream = new Stream();
  stream.connect(threadId, machine);
  await new Promise(setImmediate);
  const row = (itemId) => {
    const entry = stream.transcriptEntries.find((candidate) => candidate.itemId === itemId);
    return stream.entry(entry.seq).values[0];
  };
  assert.equal(row("retained").approval, "approvedForSession");
  assert.equal(row("automatic").approval, undefined);

  for (const decision of ["approved", "denied"]) {
    const turnId = `turn-${decision}`;
    const itemId = `command-${decision}`;
    machine.emitNotification({
      method: "item/started",
      params: { threadId, turnId, item: approvalCommand(itemId, "inProgress") },
    });
    machine.emitServerRequest({
      method: "item/commandExecution/requestApproval",
      id: 18,
      params: { threadId, turnId, itemId },
    });
    assert.equal(row(itemId).approval, "pending");
    assert.equal(row(itemId).running, false);
    assert.equal(row("automatic").approval, undefined);
    machine.emitNotification({
      method: "serverRequest/resolved",
      params: { threadId, requestId: 18 },
    });
    machine.emitNotification({
      method: "item/approval/updated",
      params: { threadId, turnId, itemId, approval: decision },
    });
    machine.emitNotification({
      method: "item/completed",
      params: {
        threadId,
        turnId,
        item: approvalCommand(itemId, decision === "denied" ? "declined" : "completed"),
      },
    });
    assert.equal(row(itemId).approval, decision);
  }

  const turnId = "turn-file";
  const itemId = "patch";
  const file = {
    type: "fileChange",
    id: itemId,
    status: "inProgress",
    changes: [{ path: "notes.txt", kind: { type: "add" }, diff: "+edited\n" }],
  };
  machine.emitNotification({ method: "item/started", params: { threadId, turnId, item: file } });
  machine.emitServerRequest({
    method: "item/fileChange/requestApproval",
    id: 19,
    params: { threadId, turnId, itemId },
  });
  assert.equal(row(itemId).approval, "pending");
  const details = stream.activityDetailsItem(turnId, itemId);
  assert.deepEqual(details.changes, file.changes);
  assert.equal(stream.approvalForItem(turnId, details), "pending");
  machine.emitNotification({
    method: "serverRequest/resolved",
    params: { threadId, requestId: 19 },
  });
  machine.emitNotification({
    method: "item/approval/updated",
    params: { threadId, turnId, itemId, approval: "approvedForSession" },
  });
  machine.emitNotification({
    method: "item/completed",
    params: { threadId, turnId, item: { ...file, status: "completed" } },
  });
  assert.equal(row(itemId).approval, "approvedForSession");
  assert.equal(
    stream.approvalForItem(turnId, stream.activityDetailsItem(turnId, itemId)),
    "approvedForSession",
  );
  await stream.close();
});

test("Saved Diff and roster counts skip read-only activity and refresh on thread/changes/updated", async () => {
  const rootThread = {
    id: "t-root",
    name: "root",
    cwd: "/repo",
    status: { type: "idle" },
    turns: [],
  };
  const workerThread = {
    id: "t-worker",
    parentThreadId: "t-root",
    agentNickname: "worker",
    cwd: "/repo",
    status: { type: "idle" },
    turns: [],
  };
  let fileVersion = 1;
  let releaseBlockedReview;
  let blockNextReview = false;
  const makeReview = () => ({
    workspace: "/repo",
    fileCount: fileVersion,
    totalAdditions: fileVersion * 2,
    totalDeletions: 0,
    changes: [
      {
        changeId: `c${fileVersion}`,
        sequence: fileVersion,
        threadId: "t-worker",
        authorThreadId: "t-worker",
        sourceLabel: "Agent fs",
        paths: [`f${fileVersion}.ts`],
      },
    ],
    files: [
      {
        path: `f${fileVersion}.ts`,
        absolutePath: `/repo/f${fileVersion}.ts`,
        changeIds: [`c${fileVersion}`],
        status: "A",
        unifiedDiff: "+line\n",
        additions: fileVersion * 2,
        deletions: 0,
        scope: "workspace",
      },
    ],
  });
  const machine = fakeMachine({
    "thread/resume": () => ({ thread: rootThread }),
    "thread/subtree/list": () => ({ data: [rootThread, workerThread] }),
    "thread/changes/read": (params) => {
      if (params.callerCountsOnly) {
        return {
          fileCount: fileVersion,
          totalAdditions: fileVersion * 2,
          totalDeletions: 0,
          callers: [{ threadId: "t-worker", additions: fileVersion * 2, deletions: 0 }],
        };
      }
      if (params.receiptItemIds) {
        return { workspace: "/repo", changes: [], files: [] };
      }
      if (blockNextReview) {
        blockNextReview = false;
        return new Promise((resolve) => {
          releaseBlockedReview = () => resolve(makeReview());
        });
      }
      return makeReview();
    },
  });

  const reviewReads = () =>
    machine.requests.filter(
      (r) =>
        r.method === "thread/changes/read" &&
        !r.params.callerCountsOnly &&
        !r.params.receiptItemIds,
    ).length;
  const countReads = () =>
    machine.requests.filter((r) => r.method === "thread/changes/read" && r.params.callerCountsOnly)
      .length;
  const receiptReads = () =>
    machine.requests.filter((r) => r.method === "thread/changes/read" && r.params.receiptItemIds)
      .length;

  const s = new Stream();
  s.connect("t-root", machine);
  await new Promise(setImmediate);
  assert.equal(reviewReads(), 1);
  assert.equal(countReads(), 1);

  // Read-only commands (including unknown commandAction and userShell) and turn/completed
  // must not trigger Saved Diff or roster count refreshes, while per-item receipts still run.
  machine.emitNotification({
    method: "turn/started",
    params: { threadId: "t-root", turn: { id: "turn-ro", status: "inProgress", items: [] } },
  });
  machine.emitNotification({
    method: "item/completed",
    params: {
      threadId: "t-root",
      turnId: "turn-ro",
      item: {
        type: "commandExecution",
        id: "cmd-pwd",
        command: "pwd",
        cwd: "/repo",
        source: "agent",
        commandActions: [{ type: "unknown", command: "pwd" }],
        status: "completed",
        exitCode: 0,
      },
    },
  });
  machine.emitNotification({
    method: "item/completed",
    params: {
      threadId: "t-root",
      turnId: "turn-ro",
      item: {
        type: "commandExecution",
        id: "cmd-user",
        command: "pwd",
        cwd: "/repo",
        source: "userShell",
        status: "completed",
        exitCode: 0,
      },
    },
  });
  machine.emitNotification({
    method: "turn/completed",
    params: { threadId: "t-root", turn: { id: "turn-ro", status: "completed", items: [] } },
  });
  await new Promise(setImmediate);
  assert.equal(
    reviewReads(),
    1,
    "read-only commands and turn/completed must not refresh Saved Diff",
  );
  assert.equal(
    countReads(),
    1,
    "read-only commands and turn/completed must not refresh roster counts",
  );
  assert.equal(receiptReads(), 2, "per-item command receipts must still run");

  // A burst of thread/changes/updated notifications coalesces into in-flight + one trailing read.
  fileVersion = 2;
  blockNextReview = true;
  machine.emitNotification({
    method: "thread/changes/updated",
    params: { rootThreadId: "t-root", threadId: "t-worker" },
  });
  fileVersion = 3;
  machine.emitNotification({
    method: "thread/changes/updated",
    params: { rootThreadId: "t-root", threadId: "t-worker" },
  });
  machine.emitNotification({
    method: "thread/changes/updated",
    params: { rootThreadId: "t-root", threadId: "t-worker" },
  });
  machine.emitNotification({
    method: "turn/diff/updated",
    params: { threadId: "t-root", turnId: "latest", diff: "" },
  });
  assert.equal(reviewReads(), 2, "burst while in flight must not stack overlapping reads");
  releaseBlockedReview();
  await new Promise(setImmediate);
  await new Promise(setImmediate);
  assert.equal(reviewReads(), 3, "exactly one trailing read catches the coalesced burst");
  assert.equal(s.review?.fileCount, 3);
  assert.equal(
    countReads(),
    3,
    "burst coalesces roster count reads into in-flight plus one trailing read",
  );
  assert.deepEqual(s.rosterLines["t-worker"], { Added: 6, Removed: 0 });

  // Warm unselected stream defers refresh until re-selected.
  s.setSelected(false);
  fileVersion = 4;
  machine.emitNotification({
    method: "thread/changes/updated",
    params: { rootThreadId: "t-root", threadId: "t-worker" },
  });
  await new Promise(setImmediate);
  assert.equal(reviewReads(), 3, "unselected stream must defer Saved Diff refresh");
  s.setSelected(true);
  await new Promise(setImmediate);
  assert.equal(reviewReads(), 4, "selecting the stream flushes the deferred Saved Diff refresh");
  assert.equal(s.review?.fileCount, 4);

  // Explicit refresh via refreshChanges(), thread/reverted, and reconnect still refreshes Saved Diff.
  s.refreshChanges();
  await new Promise(setImmediate);
  assert.equal(reviewReads(), 5, "refreshChanges must refresh Saved Diff");
  machine.emitNotification({ method: "thread/reverted", params: { threadId: "t-root" } });
  await new Promise(setImmediate);
  assert.equal(reviewReads(), 6, "thread/reverted must refresh Saved Diff");
  machine.emitOpen();
  await new Promise(setImmediate);
  assert.equal(reviewReads(), 7, "reconnect must refresh Saved Diff");
  await s.close();
});

test("Saved Diff refresh coalescing survives turn/completed and stale reconnect settlement", async () => {
  const rootThread = {
    id: "t-root",
    name: "root",
    cwd: "/repo",
    status: { type: "idle" },
    turns: [],
  };
  let fileVersion = 1;
  let releaseBlockedReview;
  let blockNextReview = false;
  const makeReview = () => ({
    workspace: "/repo",
    fileCount: fileVersion,
    totalAdditions: fileVersion * 2,
    totalDeletions: 0,
    changes: [
      {
        changeId: `c${fileVersion}`,
        sequence: fileVersion,
        threadId: "t-root",
        authorThreadId: "t-root",
        sourceLabel: "Agent fs",
        paths: [`f${fileVersion}.ts`],
      },
    ],
    files: [
      {
        path: `f${fileVersion}.ts`,
        absolutePath: `/repo/f${fileVersion}.ts`,
        changeIds: [`c${fileVersion}`],
        status: "A",
        unifiedDiff: "+line\n",
        additions: fileVersion * 2,
        deletions: 0,
        scope: "workspace",
      },
    ],
  });
  const machine = fakeMachine({
    "thread/resume": () => ({ thread: rootThread }),
    "thread/subtree/list": () => ({ data: [rootThread] }),
    "thread/changes/read": (params) => {
      if (params.callerCountsOnly) {
        return {
          fileCount: fileVersion,
          totalAdditions: fileVersion * 2,
          totalDeletions: 0,
          callers: [],
        };
      }
      if (params.receiptItemIds) {
        return { workspace: "/repo", changes: [], files: [] };
      }
      if (blockNextReview) {
        blockNextReview = false;
        return new Promise((resolve) => {
          releaseBlockedReview = () => resolve(makeReview());
        });
      }
      return makeReview();
    },
  });

  const reviewReads = () =>
    machine.requests.filter(
      (r) =>
        r.method === "thread/changes/read" &&
        !r.params.callerCountsOnly &&
        !r.params.receiptItemIds,
    ).length;

  const s = new Stream();
  s.connect("t-root", machine);
  await new Promise(setImmediate);
  assert.equal(reviewReads(), 1);
  assert.equal(s.review?.fileCount, 1);

  // 1. turn/completed during an in-flight refresh must neither drop queued refreshes nor allow overlapping loops.
  machine.emitNotification({
    method: "turn/started",
    params: { threadId: "t-root", turn: { id: "turn-1", status: "inProgress", items: [] } },
  });
  blockNextReview = true;
  fileVersion = 2;
  machine.emitNotification({
    method: "thread/changes/updated",
    params: { rootThreadId: "t-root", threadId: "t-root" },
  });
  assert.equal(reviewReads(), 2);

  fileVersion = 3;
  machine.emitNotification({
    method: "thread/changes/updated",
    params: { rootThreadId: "t-root", threadId: "t-root" },
  });
  machine.emitNotification({
    method: "turn/completed",
    params: { threadId: "t-root", turn: { id: "turn-1", status: "completed", items: [] } },
  });
  machine.emitNotification({
    method: "thread/changes/updated",
    params: { rootThreadId: "t-root", threadId: "t-root" },
  });
  assert.equal(reviewReads(), 2, "turn/completed must not allow an overlapping review read");

  releaseBlockedReview();
  await new Promise(setImmediate);
  await new Promise(setImmediate);
  assert.equal(reviewReads(), 3, "queued trailing refresh must run after turn/completed");
  assert.equal(s.review?.fileCount, 3);

  // 2. Reconnect (onOpen) while an older refresh loop is still settling must not let the stale finally clear loop B's token.
  blockNextReview = true;
  fileVersion = 4;
  machine.emitNotification({
    method: "thread/changes/updated",
    params: { rootThreadId: "t-root", threadId: "t-root" },
  });
  assert.equal(reviewReads(), 4);
  const releaseOld = releaseBlockedReview;

  machine.emitOpen();
  await new Promise(setImmediate);
  assert.equal(reviewReads(), 5);

  blockNextReview = true;
  machine.emitNotification({
    method: "thread/changes/updated",
    params: { rootThreadId: "t-root", threadId: "t-root" },
  });
  assert.equal(reviewReads(), 6);
  const releaseNew = releaseBlockedReview;

  releaseOld();
  await new Promise(setImmediate);

  fileVersion = 5;
  machine.emitNotification({
    method: "thread/changes/updated",
    params: { rootThreadId: "t-root", threadId: "t-root" },
  });
  assert.equal(
    reviewReads(),
    6,
    "aborted refresh settlement must not clear the newer refresh token",
  );

  releaseNew();
  await new Promise(setImmediate);
  await new Promise(setImmediate);
  assert.equal(reviewReads(), 7, "coalesced trailing refresh must flush after loop B finishes");
  assert.equal(s.review?.fileCount, 5);
  await s.close();
});

test("identical thread ids on different machines keep separate drafts and attachments", () => {
  const control = new ThreadControl();
  const alpha = fakeMachine();
  const beta = fakeMachine();
  const draft = control.editor(alpha, "shared");
  draft.text = "For Alpha";
  draft.items.push({ id: "local", path: "/workspace/alpha" });
  assert.equal(control.editor(beta, "shared").text, "");
  assert.deepEqual(control.editor(beta, "shared").items, []);
  assert.equal(control.editor(alpha, "other").text, "");
  assert.equal(control.editor(alpha, "shared"), draft);
});

test("live and resumed attachment inspection stays scoped to thread and turn", async () => {
  const item = {
    type: "functionCallOutput",
    id: "source",
    name: "attachments",
    namespace: "context",
    output: "saved",
    sourceReceipts: [
      { reference: "@same", content: { type: "output", part: null, start: 0, end: 5 } },
    ],
  };
  const machine = fakeMachine({
    "thread/resume": () =>
      resumedThread("a", {
        data: [{ id: "past", status: "completed", items: [item] }],
        nextCursor: null,
      }),
    "thread/subtree/list": () => ({ data: [] }),
  });
  const stream = new Stream();
  stream.connect("a", machine);
  await new Promise(setImmediate);
  assert.deepEqual(stream.activityDetailsItem("past", "source"), item);
  for (const [threadId, output] of [
    ["a", "fresh"],
    ["b", "other"],
  ]) {
    machine.emitNotification({
      method: "item/completed",
      params: { threadId, turnId: "now", item: { ...item, output } },
    });
  }
  assert.equal(stream.activityDetailsItem("now", "source")?.output, "fresh");
  assert.equal(stream.activityDetailsItem("past", "source")?.output, "saved");
  assert.equal(stream.activityDetailsItem("missing", "source"), undefined);
  assert.equal(stream.activityDetailsItem("past", "expired"), undefined);
  stream.close();
});

test("persistent model eligibility and effort fallback", () => {
  const astra = {
    id: "gpt-6.3-astra",
    model: "gpt-6.3-astra",
    displayName: "GPT-6.3-Astra",
    hidden: false,
    defaultReasoningEffort: "low",
    supportedReasoningEfforts: [
      { reasoningEffort: "low", description: "Fast" },
      { reasoningEffort: "high", description: "Deep" },
      { reasoningEffort: "persistent", description: "Keep working" },
    ],
  };
  const reserve = {
    id: "gpt-reserve",
    model: "gpt-reserve",
    displayName: "Luna Reserve",
    hidden: false,
    defaultReasoningEffort: "low",
    supportedReasoningEfforts: [{ reasoningEffort: "persistent", description: "Keep working" }],
  };
  const hidden = { ...astra, id: "hidden-astra", model: "hidden-astra", hidden: true };
  const standard = {
    id: "gpt-6.2-sol",
    model: "gpt-6.2-sol",
    displayName: "GPT-6.2 Sol",
    hidden: false,
    defaultReasoningEffort: "medium",
    supportedReasoningEfforts: [
      { reasoningEffort: "medium", description: "Balanced" },
      { reasoningEffort: "high", description: "Deep" },
    ],
  };

  assert.equal(supportsPersistent(astra), true);
  assert.equal(supportsPersistent(reserve), false);
  assert.equal(supportsPersistent(hidden), false);
  assert.equal(supportsPersistent(standard), false);
  assert.deepEqual(
    persistentModels([standard, astra, reserve, hidden]).map((m) => m.model),
    ["gpt-6.3-astra"],
  );

  assert.equal(resolveEffortAfterPersistent(astra, "high"), "high");
  assert.equal(resolveEffortAfterPersistent(astra, "xhigh"), "low");
  assert.equal(
    resolveEffortAfterPersistent(
      {
        ...astra,
        defaultReasoningEffort: "persistent",
        supportedReasoningEfforts: [
          { reasoningEffort: "persistent", description: "Keep working" },
          { reasoningEffort: "medium", description: "Balanced" },
        ],
      },
      undefined,
    ),
    "medium",
  );
  assert.equal(
    resolveEffortAfterPersistent(
      {
        ...astra,
        defaultReasoningEffort: "persistent",
        supportedReasoningEfforts: [{ reasoningEffort: "persistent", description: "Keep working" }],
      },
      "high",
    ),
    undefined,
  );
  assert.equal(
    resolveSideChatEffortAfterPersistent({
      ...astra,
      defaultReasoningEffort: "persistent",
      supportedReasoningEfforts: [
        { reasoningEffort: "low", description: "Fast" },
        { reasoningEffort: "medium", description: "Balanced" },
        { reasoningEffort: "persistent", description: "Keep working" },
      ],
    }),
    "medium",
  );
  assert.equal(formatEffortLabel("persistent"), "∞ Persistent");
  assert.equal(formatEffortLabel("high"), "high");
});

test("/persistent and /persistence toggle, pick eligible models, and restore effort", async () => {
  const models = [
    {
      id: "gpt-6.2-sol",
      model: "gpt-6.2-sol",
      displayName: "GPT-6.2 Sol",
      hidden: false,
      defaultReasoningEffort: "medium",
      supportedReasoningEfforts: [
        { reasoningEffort: "medium", description: "Balanced" },
        { reasoningEffort: "high", description: "Deep" },
      ],
    },
    {
      id: "gpt-6.3-astra",
      model: "gpt-6.3-astra",
      displayName: "GPT-6.3-Astra",
      hidden: false,
      defaultReasoningEffort: "low",
      supportedReasoningEfforts: [
        { reasoningEffort: "low", description: "Fast" },
        { reasoningEffort: "high", description: "Deep" },
        { reasoningEffort: "persistent", description: "Keep working" },
      ],
    },
    {
      id: "gpt-reserve",
      model: "gpt-reserve",
      displayName: "Luna Reserve",
      hidden: false,
      defaultReasoningEffort: "low",
      supportedReasoningEfforts: [{ reasoningEffort: "persistent", description: "Keep working" }],
    },
  ];
  const control = new ThreadControl();
  const machine = fakeMachine({
    "hooks/list": () => ({ data: [] }),
    "model/list": () => ({ data: models }),
    "thread/settings/update": () => ({}),
  });
  control.connect("t1", machine, "t1");
  await control.reviewHooks(true);
  const previousSession = streams.current.session;
  try {
    streams.current.session = { thread: "t1", model: "gpt-6.2-sol", effort: "medium" };
    assert.equal(await control.sendInput("/persistent extra", []), "Usage: /persistent");

    let picked;
    const slashActions = {
      archive() {},
      rewind() {
        return undefined;
      },
      pickPersistentModel(eligible) {
        picked = eligible;
      },
      async oneOff() {
        return undefined;
      },
    };
    assert.equal(await control.sendInput("/persistent", [], { slashActions }), undefined);
    assert.deepEqual(
      picked.map((m) => m.model),
      ["gpt-6.3-astra"],
    );

    // Picking an eligible model updates both model and effort atomically.
    assert.equal(await control.enablePersistentMode("gpt-6.3-astra"), undefined);
    streams.current.session = { thread: "t1", model: "gpt-6.3-astra", effort: PERSISTENT_EFFORT };

    // Disabling via /persistence falls back to default "low" because "medium" isn't supported by astra.
    assert.equal(await control.sendInput("/persistence", [], { slashActions }), undefined);

    // On eligible astra with "high", enabling and disabling restores "high".
    streams.current.session = { thread: "t1", model: "gpt-6.3-astra", effort: "high" };
    assert.equal(await control.sendInput("/persistent", [], { slashActions }), undefined);
    streams.current.session = { thread: "t1", model: "gpt-6.3-astra", effort: PERSISTENT_EFFORT };
    assert.equal(await control.sendInput("/persistent", [], { slashActions }), undefined);

    const updates = machine.requests
      .filter(({ method }) => method === "thread/settings/update")
      .map(({ params }) => params);
    assert.deepEqual(updates, [
      { threadId: "t1", model: "gpt-6.3-astra", effort: "persistent" },
      { threadId: "t1", effort: "low" },
      { threadId: "t1", effort: "persistent" },
      { threadId: "t1", effort: "high" },
    ]);
  } finally {
    streams.current.session = previousSession;
  }
});

test("/persistent discards stale catalog responses after switching threads on the same machine", async () => {
  const control = new ThreadControl();
  let resolveModels;
  const machine = fakeMachine({
    "model/list": () =>
      new Promise((resolve) => {
        resolveModels = resolve;
      }),
    "thread/settings/update": () => ({}),
  });
  control.connect("alpha", machine, "alpha");
  await control.reviewHooks(true);
  const previousSession = streams.current.session;
  try {
    streams.current.session = { thread: "alpha", model: "gpt-6.2-sol", effort: "medium" };
    let pickerCalled = false;
    const slashActions = {
      archive() {},
      rewind() {
        return undefined;
      },
      pickPersistentModel() {
        pickerCalled = true;
      },
      async oneOff() {
        return undefined;
      },
    };
    const pending = control.sendInput("/persistent", [], { slashActions });
    // Switch to another thread on the same machine before Alpha's model/list resolves.
    control.connect("beta", machine, "beta");
    streams.current.session = { thread: "beta", model: "gpt-6.2-sol", effort: "high" };
    resolveModels({
      data: [
        {
          id: "gpt-6.3-astra",
          model: "gpt-6.3-astra",
          displayName: "GPT-6.3-Astra",
          hidden: false,
          defaultReasoningEffort: "low",
          supportedReasoningEfforts: [
            { reasoningEffort: "low", description: "Fast" },
            { reasoningEffort: "persistent", description: "Keep working" },
          ],
        },
      ],
    });
    assert.equal(await pending, undefined);
    assert.equal(pickerCalled, false);
    assert.equal(
      await control.enablePersistentMode("gpt-6.3-astra", { id: "alpha", machine }),
      undefined,
    );
    assert.deepEqual(
      machine.requests.filter(({ method }) => method === "thread/settings/update"),
      [],
    );
  } finally {
    streams.current.session = previousSession;
  }
});

for (const text of ["!inspect logs", "/archive"]) {
  test("completed suggestion sends literal " + text + " without spending the draft", async () => {
    storage.clear();
    const machine = fakeMachine({
      "thread/resume": () => resumedThread("offer"),
      "turn/start": () => ({ turn: { id: "next" } }),
    });
    const previous = streams.current;
    const stream = (streams.current = new Stream());
    const control = new ThreadControl();
    stream.connect("offer", machine);
    control.connect("offer", machine);
    const emit = (method, params) =>
      machine.emitNotification({ method, params: { threadId: "offer", ...params } });
    try {
      await stream.refresh();
      await control.reviewHooks(true);
      const editor = control.editor(machine, "offer");
      editor.text = "Keep this";
      editor.items = [{ name: "keep.png" }];
      const reply = {
        id: "reply",
        type: "agentMessage",
        phase: "final_answer",
        text: "Done.\n<follow_up_actions><action>" + text + "</action></follow_up_actions>",
      };
      const turn = { id: "first", items: [], itemsView: "summary" };
      emit("turn/started", { turn: { ...turn, status: "inProgress" } });
      emit("item/started", { turnId: turn.id, item: { ...reply, text: "" } });
      emit("item/agentMessage/delta", { turnId: turn.id, itemId: reply.id, delta: reply.text });
      assert.equal(stream.entry(1).text, "Done.");
      assert.equal(control.followUp, undefined);
      emit("item/completed", { turnId: turn.id, item: reply });
      assert.equal(stream.entry(1).text, "Done.");
      assert.equal(control.followUp, undefined);
      emit("turn/completed", { turn: { ...turn, status: "completed" } });
      const offer = control.followUp;
      assert.equal(offer.text, "Done.");
      assert.deepEqual(offer.followUps.actions, [{ label: text, query: text }]);
      control.requestCatchUpPrediction(turn.id, 0);
      assert.ok(!machine.requests.some((r) => r.method === "thread/prediction/request"));
      control.prompts = { approvals: [{ id: 1 }], questions: [] };
      assert.equal(control.followUp, undefined);
      assert.ok(await control.sendInput(text, [], { followUp: offer }));
      control.prompts = { approvals: [], questions: [] };
      assert.equal(await control.sendInput(text, [], { followUp: offer }), undefined);
      assert.equal(control.followUp, undefined);
      assert.ok(await control.sendInput(text, [], { followUp: offer }));
      const turns = machine.requests.filter((r) => r.method === "turn/start");
      assert.equal(turns.length, 1);
      assert.equal(turns[0].params.expectedPreviousTurnId, turn.id);
      assert.deepEqual(turns[0].params.input, [{ type: "text", text, text_elements: [] }]);
      assert.equal(stream.transcriptEntries.at(-1).text, text);
      assert.equal(editor.text, "Keep this");
      assert.deepEqual(editor.items, [{ name: "keep.png" }]);
    } finally {
      control.release();
      await stream.close();
      streams.current = previous;
    }
  });
}

test("send and steer echo until their own native item arrives, even across RPC replies", async () => {
  const machine = fakeMachine({
    "thread/resume": () => resumedThread("echo"),
    "turn/start": () => ({ turn: { id: "one" } }),
  });
  const previous = streams.current;
  const stream = (streams.current = new Stream());
  const control = new ThreadControl();
  stream.connect("echo", machine);
  control.connect("echo", machine);
  try {
    await stream.refresh();
    await control.reviewHooks(true);
    await control.sendInput("same");
    assert.deepEqual(
      stream.transcriptEntries.map((e) => e.text),
      ["same"],
    );
    stream.activeTurnId = "one";
    await control.sendInput("same");
    const requests = machine.requests.filter((r) =>
      ["turn/start", "turn/steer"].includes(r.method),
    );
    assert.deepEqual(
      requests.map((r) => r.method),
      ["turn/start", "turn/steer"],
    );
    assert.deepEqual(
      stream.transcriptEntries.map((e) => e.text),
      ["same", "same"],
    );
    for (const { params } of requests) {
      machine.emitNotification({
        method: "item/completed",
        params: {
          threadId: "echo",
          turnId: "one",
          item: {
            type: "userMessage",
            id: "native-" + params.clientUserMessageId,
            clientId: params.clientUserMessageId,
            content: params.input,
          },
        },
      });
      assert.deepEqual(
        stream.transcriptEntries.map((e) => e.text),
        ["same", "same"],
      );
    }
    assert.ok(stream.transcriptEntries.every((e) => e.itemId.startsWith("native-")));
  } finally {
    control.release();
    await stream.close();
    streams.current = previous;
  }
});

test("latestDelivery tracks sending -> sent -> delivered -> read, retries, failures, and steer isolation", async () => {
  let resolveStart;
  let startCalls = 0;
  let rejectNextStart = false;
  const machine = fakeMachine({
    "thread/resume": () => resumedThread("delivery"),
    "turn/start": () => {
      startCalls++;
      if (rejectNextStart) {
        rejectNextStart = false;
        return Promise.reject(new TransportError("RPC refused", "refused"));
      }
      if (startCalls === 1) {
        return new Promise((resolve) => {
          resolveStart = resolve;
        });
      }
      return { turn: { id: "turn-2", status: "inProgress" } };
    },
    "turn/steer": () => ({ turnId: "turn-2" }),
  });
  const previous = streams.current;
  const stream = (streams.current = new Stream());
  const control = new ThreadControl();
  stream.connect("delivery", machine);
  control.connect("delivery", machine);
  try {
    await stream.refresh();
    await control.reviewHooks(true);

    // 1. Happy path with fast WS notifications racing ahead of RPC resolution.
    const sendPromise = control.sendInput("first");
    await new Promise(setImmediate);
    assert.equal(stream.latestDelivery?.state, "sending");
    const firstClientId = stream.latestDelivery.clientId;
    machine.emitNotification({
      method: "item/completed",
      params: {
        threadId: "delivery",
        turnId: "turn-1",
        item: {
          type: "userMessage",
          id: "u1",
          clientId: firstClientId,
          content: [{ type: "text", text: "first" }],
        },
      },
    });
    assert.deepEqual(stream.latestDelivery, {
      clientId: firstClientId,
      itemId: "u1",
      turnId: "turn-1",
      state: "sent",
    });
    machine.emitNotification({
      method: "turn/delivery/updated",
      params: { threadId: "delivery", turnId: "turn-1", status: "delivered" },
    });
    assert.equal(stream.latestDelivery.state, "delivered");
    machine.emitNotification({
      method: "turn/delivery/updated",
      params: { threadId: "delivery", turnId: "turn-1", status: "read" },
    });
    assert.equal(stream.latestDelivery.state, "read");
    // Late delivered notification must not regress read.
    machine.emitNotification({
      method: "turn/delivery/updated",
      params: { threadId: "delivery", turnId: "turn-1", status: "delivered" },
    });
    assert.equal(stream.latestDelivery.state, "read");
    // Late RPC reply must not regress read.
    resolveStart({ turn: { id: "turn-1", status: "inProgress" } });
    await sendPromise;
    assert.equal(stream.latestDelivery.state, "read");
    // Clean turn/completed clears latestDelivery.
    machine.emitNotification({
      method: "turn/completed",
      params: { threadId: "delivery", turn: { id: "turn-1", status: "completed", items: [] } },
    });
    assert.equal(stream.latestDelivery, undefined);

    // 2. Pre-Sent RPC failure rolls back echo and clears latestDelivery, keeping draft in recoveries.
    rejectNextStart = true;
    await control.sendInput("blocked");
    assert.equal(stream.latestDelivery, undefined);
    assert.equal(control.recoveries.length, 1);

    // 3. Retryable error flips to failed, retry delivered recovers, terminal failure sticks.
    await control.sendInput("retry-me");
    const retryClientId = stream.latestDelivery.clientId;
    machine.emitNotification({
      method: "item/completed",
      params: {
        threadId: "delivery",
        turnId: "turn-2",
        item: {
          type: "userMessage",
          id: "u2",
          clientId: retryClientId,
          content: [{ type: "text", text: "retry-me" }],
        },
      },
    });
    machine.emitNotification({
      method: "turn/delivery/updated",
      params: { threadId: "delivery", turnId: "turn-2", status: "delivered" },
    });
    assert.equal(stream.latestDelivery.state, "delivered");
    machine.emitNotification({
      method: "error",
      params: {
        threadId: "delivery",
        turnId: "turn-2",
        willRetry: true,
        error: { message: "Temporary disconnect" },
      },
    });
    assert.equal(stream.latestDelivery.state, "failed");
    assert.equal(stream.latestDelivery.error, "Temporary disconnect");
    machine.emitNotification({
      method: "turn/delivery/updated",
      params: { threadId: "delivery", turnId: "turn-2", status: "delivered" },
    });
    assert.equal(stream.latestDelivery.state, "delivered");
    assert.equal(stream.latestDelivery.error, undefined);

    // 4. Steer echo ignores turn/delivery/updated until its native userMessage binds.
    stream.activeTurnId = "turn-2";
    await control.sendInput("steer-msg");
    const steerClientId = stream.latestDelivery.clientId;
    assert.equal(stream.latestDelivery.state, "sent");
    assert.equal(stream.latestDelivery.itemId, undefined);
    machine.emitNotification({
      method: "turn/delivery/updated",
      params: { threadId: "delivery", turnId: "turn-2", status: "read" },
    });
    assert.equal(stream.latestDelivery.state, "sent");
    machine.emitNotification({
      method: "item/completed",
      params: {
        threadId: "delivery",
        turnId: "turn-2",
        item: {
          type: "userMessage",
          id: "u3",
          clientId: steerClientId,
          content: [{ type: "text", text: "steer-msg" }],
        },
      },
    });
    assert.equal(stream.latestDelivery.itemId, "u3");
    machine.emitNotification({
      method: "item/reasoning/summaryPartAdded",
      params: { threadId: "delivery", turnId: "turn-2", itemId: "r1", summaryIndex: 0 },
    });
    assert.equal(stream.latestDelivery.state, "read");
    machine.emitNotification({
      method: "turn/completed",
      params: {
        threadId: "delivery",
        turn: {
          id: "turn-2",
          status: "failed",
          items: [],
          error: { message: "Upstream failed" },
        },
      },
    });
    assert.equal(stream.latestDelivery.state, "failed");
    assert.equal(stream.latestDelivery.error, "Upstream failed");
    assert.equal(stream.latestDelivery.terminal, true);
    // Terminal failed must ignore late non-terminal delivery updates.
    machine.emitNotification({
      method: "turn/delivery/updated",
      params: { threadId: "delivery", turnId: "turn-2", status: "delivered" },
    });
    assert.equal(stream.latestDelivery.state, "failed");
    machine.emitNotification({
      method: "turn/delivery/updated",
      params: { threadId: "delivery", turnId: "turn-2", status: "read" },
    });
    assert.equal(stream.latestDelivery.state, "failed");

    // 5. Fast turn/completed carrying userMessage before turnId is bound reconciles atomically.
    const fastCompleted = control.sendInput("fast-done");
    await new Promise(setImmediate);
    const fastCompletedClientId = stream.latestDelivery.clientId;
    machine.emitNotification({
      method: "turn/completed",
      params: {
        threadId: "delivery",
        turn: {
          id: "turn-fast-done",
          status: "completed",
          items: [
            {
              type: "userMessage",
              id: "u-fast-done",
              clientId: fastCompletedClientId,
              content: [{ type: "text", text: "fast-done" }],
            },
          ],
        },
      },
    });
    assert.equal(stream.latestDelivery, undefined);
    await fastCompleted;

    const fastInterrupted = control.sendInput("fast-stop");
    await new Promise(setImmediate);
    const fastInterruptedClientId = stream.latestDelivery.clientId;
    machine.emitNotification({
      method: "turn/completed",
      params: {
        threadId: "delivery",
        turn: {
          id: "turn-fast-stop",
          status: "interrupted",
          items: [
            {
              type: "userMessage",
              id: "u-fast-stop",
              clientId: fastInterruptedClientId,
              content: [{ type: "text", text: "fast-stop" }],
            },
          ],
        },
      },
    });
    assert.equal(stream.latestDelivery, undefined);
    await fastInterrupted;

    const fastFailed = control.sendInput("fast-fail");
    await new Promise(setImmediate);
    const fastFailedClientId = stream.latestDelivery.clientId;
    machine.emitNotification({
      method: "turn/completed",
      params: {
        threadId: "delivery",
        turn: {
          id: "turn-fast-fail",
          status: "failed",
          error: { message: "Fast upstream error" },
          items: [
            {
              type: "userMessage",
              id: "u-fast-fail",
              clientId: fastFailedClientId,
              content: [{ type: "text", text: "fast-fail" }],
            },
          ],
        },
      },
    });
    assert.equal(stream.latestDelivery?.state, "failed");
    assert.equal(stream.latestDelivery?.error, "Fast upstream error");
    assert.equal(stream.latestDelivery?.terminal, true);
    await fastFailed;

    // 6. Error with willRetry: false locks terminal against late delivery updates.
    await control.sendInput("fatal-err");
    const fatalClientId = stream.latestDelivery.clientId;
    machine.emitNotification({
      method: "item/completed",
      params: {
        threadId: "delivery",
        turnId: "turn-fatal",
        item: {
          type: "userMessage",
          id: "u-fatal",
          clientId: fatalClientId,
          content: [{ type: "text", text: "fatal-err" }],
        },
      },
    });
    machine.emitNotification({
      method: "error",
      params: {
        threadId: "delivery",
        turnId: "turn-fatal",
        willRetry: false,
        error: { message: "Quota exhausted" },
      },
    });
    assert.equal(stream.latestDelivery?.state, "failed");
    assert.equal(stream.latestDelivery?.terminal, true);
    machine.emitNotification({
      method: "turn/delivery/updated",
      params: { threadId: "delivery", turnId: "turn-fatal", status: "read" },
    });
    assert.equal(stream.latestDelivery?.state, "failed");

    // 7. thread/reverted clears latestDelivery.
    machine.emitNotification({
      method: "thread/reverted",
      params: { threadId: "delivery", turns: [] },
    });
    assert.equal(stream.latestDelivery, undefined);

    // 8. Two consecutive identical prompts bind strictly to the second clientId.
    await control.sendInput("same text");
    const dupFirstClientId = stream.latestDelivery.clientId;
    await control.sendInput("same text");
    const dupSecondClientId = stream.latestDelivery.clientId;
    assert.notEqual(dupFirstClientId, dupSecondClientId);
    machine.emitNotification({
      method: "item/completed",
      params: {
        threadId: "delivery",
        turnId: "turn-dup-1",
        item: {
          type: "userMessage",
          id: "u-dup-1",
          clientId: dupFirstClientId,
          content: [{ type: "text", text: "same text" }],
        },
      },
    });
    assert.equal(stream.latestDelivery?.itemId, undefined);
    machine.emitNotification({
      method: "item/completed",
      params: {
        threadId: "delivery",
        turnId: "turn-dup-2",
        item: {
          type: "userMessage",
          id: "u-dup-2",
          clientId: dupSecondClientId,
          content: [{ type: "text", text: "same text" }],
        },
      },
    });
    assert.equal(stream.latestDelivery?.itemId, "u-dup-2");
    assert.equal(stream.latestDelivery?.turnId, "turn-dup-2");

    // 9. stream.close() clears latestDelivery.
    stream.echoMessage(machine, "delivery", "resume-c2", [{ type: "text", text: "resume2" }]);
    assert.equal(stream.latestDelivery?.clientId, "resume-c2");
    await stream.close();
    assert.equal(stream.latestDelivery, undefined);
  } finally {
    control.release();
    await stream.close();
    streams.current = previous;
  }
});

test("latestDelivery reconciles unbound echo when thread/resume returns terminal turn", async () => {
  let resumeCompleted = false;
  let resumeFailed = false;
  const machine = fakeMachine({
    "thread/resume": () => {
      const base = resumedThread("resume-delivery");
      if (resumeFailed) {
        return {
          ...base,
          thread: {
            ...base.thread,
            turns: [
              {
                id: "t-fail",
                status: "failed",
                error: { message: "Resumed failure" },
                items: [
                  {
                    type: "userMessage",
                    id: "u-fail",
                    clientId: "c-fail",
                    content: [{ type: "text", text: "fail" }],
                  },
                ],
              },
            ],
          },
        };
      }
      if (resumeCompleted) {
        return {
          ...base,
          thread: {
            ...base.thread,
            turns: [
              {
                id: "t-done",
                status: "completed",
                items: [
                  {
                    type: "userMessage",
                    id: "u-done",
                    clientId: "c-done",
                    content: [{ type: "text", text: "done" }],
                  },
                ],
              },
            ],
          },
        };
      }
      return base;
    },
  });
  const previous = streams.current;
  const stream = (streams.current = new Stream());
  stream.connect("resume-delivery", machine);
  try {
    await stream.refresh();
    stream.echoMessage(machine, "resume-delivery", "c-done", [{ type: "text", text: "done" }]);
    assert.equal(stream.latestDelivery?.state, "sending");
    resumeCompleted = true;
    await stream.refresh();
    assert.equal(stream.latestDelivery, undefined);

    stream.echoMessage(machine, "resume-delivery", "c-fail", [{ type: "text", text: "fail" }]);
    assert.equal(stream.latestDelivery?.state, "sending");
    resumeFailed = true;
    await stream.refresh();
    assert.equal(stream.latestDelivery?.state, "failed");
    assert.equal(stream.latestDelivery?.error, "Resumed failure");
    assert.equal(stream.latestDelivery?.terminal, true);
  } finally {
    await stream.close();
    streams.current = previous;
  }
});

test("Stream retries thread/resume after thread/closed when server reports thread is closing", async () => {
  let resumeAttempts = 0;
  let readAttempts = 0;
  const machine = fakeMachine({
    "thread/resume": () => {
      resumeAttempts++;
      if (resumeAttempts === 1) {
        setTimeout(() => {
          machine.emitNotification({ method: "thread/closed", params: { threadId: "closing-1" } });
        }, 0);
        throw new TransportError(
          "thread closing-1 is closing; retry thread/resume after the thread is closed",
          "refused",
        );
      }
      return resumedThread("closing-1");
    },
    "thread/read": () => {
      readAttempts++;
      return { thread: resumedThread("closing-1").thread };
    },
  });
  const stream = new Stream();
  stream.connect("closing-1", machine);
  try {
    await stream.refresh();
    assert.equal(resumeAttempts, 2);
    assert.equal(readAttempts, 0);
    assert.equal(stream.attached, true);
  } finally {
    await stream.close();
  }
});

test("sendInput re-resumes an idle thread after thread/closed before calling turn/start", async () => {
  let loaded = true;
  let resumes = 0;
  const machine = fakeMachine({
    "thread/resume": () => {
      resumes++;
      loaded = true;
      return resumedThread("reopen-1");
    },
    "turn/start": () => {
      if (!loaded) throw new TransportError("thread not found: reopen-1", "refused");
      return { turn: { id: "t-follow" } };
    },
  });
  const previous = streams.current;
  const stream = (streams.current = new Stream());
  const control = new ThreadControl();
  stream.connect("reopen-1", machine);
  control.connect("reopen-1", machine);
  try {
    await stream.refresh();
    await control.reviewHooks(true);
    assert.equal(resumes, 1);
    assert.equal(stream.attached, true);

    loaded = false;
    machine.emitNotification({ method: "thread/closed", params: { threadId: "reopen-1" } });
    assert.equal(stream.attached, false);

    const err = await control.sendInput("follow up after quit");
    assert.equal(err, undefined);
    assert.equal(resumes, 2);
    assert.equal(stream.attached, true);
    assert.deepEqual(
      machine.requests
        .filter((r) => r.method === "thread/resume" || r.method === "turn/start")
        .map((r) => r.method),
      ["thread/resume", "thread/resume", "turn/start"],
    );
  } finally {
    control.release();
    await stream.close();
    streams.current = previous;
  }
});

test("sendInput recovers once if turn/start races with unload and returns thread not found", async () => {
  let resumes = 0;
  let starts = 0;
  const clientIds = [];
  const machine = fakeMachine({
    "thread/resume": () => {
      resumes++;
      return resumedThread("race-1");
    },
    "turn/start": (params) => {
      starts++;
      clientIds.push(params.clientUserMessageId);
      if (starts === 1) throw new TransportError("thread not found: race-1", "refused");
      return { turn: { id: "t-retry" } };
    },
  });
  const previous = streams.current;
  const stream = (streams.current = new Stream());
  const control = new ThreadControl();
  stream.connect("race-1", machine);
  control.connect("race-1", machine);
  try {
    await stream.refresh();
    await control.reviewHooks(true);
    const err = await control.sendInput("follow up during unload race");
    assert.equal(err, undefined);
    assert.equal(resumes, 2);
    assert.equal(starts, 2);
    assert.equal(clientIds[0], clientIds[1]);
    assert.equal(stream.attached, true);
  } finally {
    control.release();
    await stream.close();
    streams.current = previous;
  }
});

test("a retry of a restored action cannot steer a newer turn", async () => {
  storage.clear();
  const page = transcriptTurnPage(1, 1, null);
  page.data[0].items[0].text =
    "Ready.\n<follow_up_actions><action>Deploy</action></follow_up_actions>";
  const machine = fakeMachine({
    "thread/resume": () => resumedThread("restored", page),
    "turn/start": () => {
      throw new TransportError("No response", "refused");
    },
  });
  const previous = streams.current;
  const stream = (streams.current = new Stream());
  const control = new ThreadControl();
  stream.connect("restored", machine);
  control.connect("restored", machine);
  try {
    await stream.refresh();
    await control.reviewHooks(true);
    assert.equal(control.followUp.turnId, "t1");
    assert.ok(await control.sendInput("Deploy", [], { followUp: control.followUp }));
    machine.emitNotification({
      method: "turn/started",
      params: { threadId: "restored", turn: { id: "t2", status: "inProgress", items: [] } },
    });
    assert.equal(stream.activeTurnId, "t2");
    await control.recover(control.recoveries[0].id, "retry");
    const requests = machine.requests.filter((r) => r.method?.startsWith("turn/"));
    assert.equal(requests.length, 2);
    assert.equal(requests[0].method, "turn/start");
    assert.equal(requests[0].params.expectedPreviousTurnId, "t1");
    assert.deepEqual(requests[1], requests[0]);
  } finally {
    control.release();
    await stream.close();
    streams.current = previous;
  }
});

test("/autocompact updates modelContextWindow via thread/settings/update", async () => {
  storage.clear();
  const machine = fakeMachine({
    "thread/resume": () => resumedThread("ac-1", transcriptTurnPage(1, 1, null)),
    "thread/settings/update": () => ({}),
  });
  const previous = streams.current;
  const stream = (streams.current = new Stream());
  const control = new ThreadControl();
  stream.connect("ac-1", machine);
  control.connect("ac-1", machine);
  try {
    await stream.refresh();
    await control.reviewHooks(true);
    assert.equal(await control.sendInput("/autocompact 500k"), undefined);
    assert.equal(await control.sendInput("/autocompact 1m"), undefined);
    assert.equal(await control.sendInput("/autocompact default"), undefined);
    assert.match(String(await control.sendInput("/autocompact 0")), /Usage: \/autocompact/);
    assert.match(String(await control.sendInput("/autocompact")), /Usage: \/autocompact/);

    const updates = machine.requests.filter((r) => r.method === "thread/settings/update");
    assert.deepEqual(
      updates.map((r) => r.params),
      [
        { threadId: "ac-1", modelContextWindow: 500_000 },
        { threadId: "ac-1", modelContextWindow: 1_000_000 },
        { threadId: "ac-1", modelContextWindow: null },
      ],
    );
  } finally {
    control.release();
    await stream.close();
    streams.current = previous;
  }
});

test("turn review scopes net reads and joins original patch fragments by ID", async () => {
  const turn = {
    turnId: "correct",
    number: 2,
    changeIds: ["apple2", "apple3"],
    filePaths: ["/repo/config"],
  };
  const machine = fakeMachine({
    "thread/resume": () => ({
      thread: { id: "t1", cwd: "/repo", status: { type: "idle" }, turns: [] },
    }),
    "thread/changes/read": (params) => {
      if (!params.changeIds)
        return {
          files: [],
          changes: [],
          turns: params.includeTurns ? [turn] : [],
        };
      if (params.paths?.[0] === "/repo/old") {
        assert.equal(params.perCapture, true);
        assert.deepEqual(params.changeIds, ["move1"]);
        return {
          changes: [{ changeId: "move1", sourceLabel: "File move" }],
          files: [
            {
              absolutePath: "/repo/new",
              movedFrom: "old",
              changeIds: ["move1"],
              status: "R",
              unifiedDiff: "rename from old\nrename to new\n",
            },
          ],
        };
      }
      assert.deepEqual(params.changeIds, turn.changeIds);
      const part = (id, patch) => ({
        absolutePath: turn.filePaths[0],
        changeIds: [id],
        status: "M",
        unifiedDiff: patch,
      });
      const changes = turn.changeIds.map((changeId) => ({
        changeId,
        sourceLabel: "File edit",
      }));
      if (!params.perCapture)
        return {
          changes,
          files: [{ ...part("apple2", "-30\n+60\n"), changeIds: turn.changeIds }],
        };
      assert.deepEqual(params.paths, turn.filePaths);
      if (!params.cursor)
        return {
          changes,
          files: [part("apple2", "-30\n")],
          nextCursor: "3:0:4",
        };
      assert.equal(params.cursor, "3:0:4");
      return {
        changes,
        files: [part("apple2", "+45\n"), part("apple3", "-45\n+60\n")],
      };
    },
  });
  const stream = new Stream();
  stream.connect("t1", machine);
  await stream.refresh();
  assert.deepEqual(stream.review.turns, [turn]);
  const signal = new AbortController().signal;
  const net = await stream.readReview(turn.changeIds, signal);
  assert.equal(net.files[0].diff.Diff, "-30\n+60\n");
  const moved = await stream.readReview(["move1"], signal, undefined, "/repo/old");
  assert.equal(moved.files[0].origins[0].Change, "move1");
  assert.equal(moved.files[0].diff.BeforePath, "old");
  assert.equal(moved.files[0].path, "/repo/new");
  const history = await stream.readReview(turn.changeIds, signal, undefined, turn.filePaths[0]);
  assert.deepEqual(
    history.files.map((file) => [file.origins[0].Change, file.diff.Diff]),
    [
      ["apple2", "-30\n+45\n"],
      ["apple3", "-45\n+60\n"],
    ],
  );
});

test("changes review preserves generated flag from thread/changes/read", async () => {
  const machine = fakeMachine({
    "thread/resume": () => ({
      thread: { id: "t1", cwd: "/repo", status: { type: "idle" }, turns: [] },
    }),
    "thread/changes/read": () => ({
      workspace: "/repo",
      changes: [
        {
          changeId: "c1",
          sequence: 1,
          threadId: "t1",
          authorThreadId: "t1",
          sourceKind: "agent_fs",
          sourceLabel: "fs",
          turnId: "turn1",
          itemId: "item1",
          workspace: "/repo",
          createdAt: 1,
          paths: ["src/app.ts", "schema/out.json"],
          incomplete: false,
        },
      ],
      files: [
        {
          path: "src/app.ts",
          absolutePath: "/repo/src/app.ts",
          changeIds: ["c1"],
          movedFrom: null,
          status: "M",
          unifiedDiff: "@@ -1 +1 @@\n-a\n+b\n",
          additions: 1,
          deletions: 1,
          isBinary: false,
          coverageNotes: [],
          scope: "workspace",
        },
        {
          path: "schema/out.json",
          absolutePath: "/repo/schema/out.json",
          changeIds: ["c1"],
          movedFrom: null,
          status: "M",
          unifiedDiff: "@@ -1 +1 @@\n-1\n+2\n",
          additions: 1,
          deletions: 1,
          isBinary: false,
          coverageNotes: [],
          scope: "workspace",
          generated: true,
        },
      ],
      filePaths: ["/repo/src/app.ts", "/repo/schema/out.json"],
      fileCount: 2,
      totalAdditions: 2,
      totalDeletions: 2,
      callers: [],
      turns: [],
      incomplete: false,
    }),
  });
  const stream = new Stream();
  stream.connect("t1", machine);
  await stream.refresh();
  assert.deepEqual(
    stream.review.files.map((file) => [file.path, Boolean(file.generated)]),
    [
      ["/repo/src/app.ts", false],
      ["/repo/schema/out.json", true],
    ],
  );
});
