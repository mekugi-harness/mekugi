import assert from "node:assert/strict";
import { afterEach, beforeEach, test } from "node:test";

const serverRecords = new Map();
const serverThreadStates = new Map();
const threadStateRequests = [];
let threadStateWriteBarrier;
let rawServerPayload;
let blockedRead = false;
let blockedWrite = false;
const storageValues = new Map();
globalThis.localStorage = {
  get length() {
    return storageValues.size;
  },
  key(index) {
    return [...storageValues.keys()][index] ?? null;
  },
  getItem(name) {
    return storageValues.get(name) ?? null;
  },
  setItem(name, value) {
    storageValues.set(name, value);
  },
  removeItem(name) {
    storageValues.delete(name);
  },
};
globalThis.fetch = async (url, init = {}) => {
  const method = (init.method ?? "GET").toUpperCase();
  if (url === "/api/machines" && method === "GET") {
    if (blockedRead) return new Response(JSON.stringify({ error: "read failed" }), { status: 500 });
    const body =
      rawServerPayload !== undefined
        ? rawServerPayload
        : JSON.stringify({ machines: [...serverRecords.values()] });
    return new Response(body, { status: 200, headers: { "Content-Type": "application/json" } });
  }
  if (typeof url === "string" && url.startsWith("/api/machines/")) {
    if (blockedWrite)
      return new Response(JSON.stringify({ error: "write failed" }), { status: 500 });
    const id = decodeURIComponent(url.slice("/api/machines/".length));
    if (method === "PUT") {
      const record = JSON.parse(init.body);
      serverRecords.set(id, record);
      return new Response(JSON.stringify(record), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    }
    if (method === "DELETE") {
      serverRecords.delete(id);
      return new Response(null, { status: 204 });
    }
  }
  if (url === "/api/threads/state" && method === "GET") {
    return new Response(JSON.stringify({ states: [...serverThreadStates.values()] }), {
      status: 200,
      headers: { "Content-Type": "application/json" },
    });
  }
  if (typeof url === "string" && url.startsWith("/api/threads/state/")) {
    const rest = url.slice("/api/threads/state/".length);
    const slash = rest.indexOf("/");
    const machineId = decodeURIComponent(rest.slice(0, slash));
    const threadId = decodeURIComponent(rest.slice(slash + 1));
    const key = machineId + "\u0000" + threadId;
    if (blockedWrite) return new Response(null, { status: 500 });
    if (threadStateWriteBarrier) await threadStateWriteBarrier();
    if (method === "PUT") {
      const patch = JSON.parse(init.body);
      threadStateRequests.push({ method, key, patch });
      const prev = serverThreadStates.get(key) ?? { machineId, threadId };
      const merged = { ...prev, ...patch, machineId, threadId };
      if (
        !merged.archived &&
        !merged.alias &&
        !merged.pinned &&
        !merged.readAt &&
        !merged.stateKey &&
        !merged.unread
      ) {
        serverThreadStates.delete(key);
      } else {
        serverThreadStates.set(key, merged);
      }
      return new Response(JSON.stringify(merged), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    }
    if (method === "DELETE") {
      threadStateRequests.push({ method, key });
      serverThreadStates.delete(key);
      return new Response(null, { status: 204 });
    }
  }
  return new Response("Not found", { status: 404 });
};
globalThis.location = { hash: "", pathname: "/", search: "", protocol: "http:" };
globalThis.history = { pushState: (_state, _title, url) => (location.hash = url) };
globalThis.addEventListener = () => {};
const { hub, isThreadUnread, Machine, threadStateKey } = await import("./hub.svelte.ts");
const { view, select, selectAcp } = await import("./view.svelte.ts");
const { acp, AcpMachineState, listedActions } = await import("./acp.svelte.ts");
const { AcpConnector } = await import("./acp-transport.ts");
const { AcpStreamAdapter } = await import("./acp-stream.svelte.ts");
const { Connector, TransportError } = await import("./transport.ts");
const Hub = hub.constructor;
const owners = [];
const started = [];
const startMachine = Machine.prototype.start;
// Network authentication and reconnection are covered through the actual browser fixture.
Machine.prototype.start = function () {
  started.push(this.id);
};
async function restore() {
  const owner = new Hub();
  owners.push(owner);
  await owner.ready;
  return owner;
}
beforeEach(() => {
  serverRecords.clear();
  serverThreadStates.clear();
  threadStateRequests.length = 0;
  threadStateWriteBarrier = undefined;
  storageValues.clear();
  rawServerPayload = undefined;
  blockedRead = blockedWrite = false;
  started.length = 0;
  Object.assign(view, {
    allMachines: undefined,
    machine: undefined,
    newThread: false,
    session: undefined,
    agent: undefined,
  });
  location.hash = "";
});
afterEach(() => {
  for (const owner of owners.splice(0)) for (const machine of owner.machines) machine.close();
});

test("the sidebar follows every page of non-archived threads across providers and sources", async () => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture");
  const requests = [];
  machine.request = async (method, params) => {
    assert.equal(method, "thread/list");
    requests.push(params);
    const page = Number(params.cursor ?? 0);
    return {
      data: [{ id: `thread-${page}`, cwd: "/project", status: { type: "idle" } }],
      nextCursor: page < 10 ? String(page + 1) : null,
    };
  };
  try {
    await machine.refreshThreads();
    assert.equal(machine.sessions.length, 11);
    assert.equal(machine.sessions[0].id, "thread-0");
    assert.equal(machine.sessions.at(-1).id, "thread-10");
    assert.ok(
      requests.every(
        ({ archived, modelProviders, sourceKinds, useStateDbOnly }) =>
          archived === false &&
          useStateDbOnly === true &&
          modelProviders.length === 0 &&
          sourceKinds.length === 10,
      ),
    );
  } finally {
    machine.close();
  }
});

test("thread read/unread patches preserve persisted pins and serialize per-thread writes", async () => {
  const owner = await restore();
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
  owner.machines = [machine];
  // Simulate a pin persisted by another tab that is not in local memory yet.
  serverThreadStates.set("m1\u0000t1", { machineId: "m1", threadId: "t1", pinned: true });

  await owner.markRead("m1", "t1", {
    id: "t1",
    title: "Pinned thread",
    status: { running: false, text: "Idle" },
    updated: 1_000,
  });
  assert.equal(threadStateRequests.length, 1);
  assert.equal("pinned" in threadStateRequests[0].patch, false);
  assert.equal(serverThreadStates.get("m1\u0000t1")?.pinned, true);
  assert.equal(owner.isPinned("m1", "t1"), true);

  // Coalesce/serialize concurrent writes for the same thread key.
  const firstGate = Promise.withResolvers();
  let calls = 0;
  threadStateWriteBarrier = async () => {
    calls += 1;
    if (calls === 1) await firstGate.promise;
  };
  const p1 = owner.togglePin("m1", "t2");
  const p2 = owner.markUnread("m1", "t2");
  const p3 = owner.markRead("m1", "t2", {
    id: "t2",
    title: "Queued thread",
    status: { running: false, text: "Idle" },
    updated: 2_000,
  });
  firstGate.resolve();
  await Promise.all([p1, p2, p3]);
  assert.deepEqual(
    {
      pinned: serverThreadStates.get("m1\u0000t2")?.pinned,
      unread: serverThreadStates.get("m1\u0000t2")?.unread,
    },
    { pinned: true, unread: false },
  );
});

test("read and unread status survive a reload without false unread from metadata updates", async () => {
  const owner = await restore();
  const listing = { id: "t", updated: 2000, status: {} };
  await owner.markUnread("m", "t");
  const afterUnread = await restore();
  assert.equal(afterUnread.isUnread("m", listing), true);
  assert.equal(afterUnread.isUnread("other", listing), false);
  await afterUnread.markRead("m", "t", listing);
  const afterRead = await restore();
  assert.equal(afterRead.isUnread("m", listing), false);
  assert.equal(afterRead.isUnread("m", { ...listing, updated: 3000 }), false);
});

test("failed pin writes restore the previous pin and surface a storage warning", async () => {
  const owner = await restore();
  await owner.togglePin("m", "t");
  blockedWrite = true;
  await owner.togglePin("m", "t");
  assert.equal(owner.isPinned("m", "t"), true);
  assert.match(owner.threadStorageError, /could not be saved/);
});

test("pinned threads sort ahead of newer unpinned threads", async () => {
  const owner = await restore();
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
  machine.sessions = [
    { id: "newer", title: "Newer", status: {}, updated: 5_000 },
    { id: "older", title: "Older", status: {}, updated: 1_000 },
  ];
  owner.machines = [machine];
  view.machine = "m1";
  assert.deepEqual(
    owner.threads.map((r) => r.thread.id),
    ["newer", "older"],
  );
  await owner.togglePin("m1", "older");
  assert.deepEqual(
    owner.threads.map((r) => r.thread.id),
    ["older", "newer"],
  );
});

test("thread order distinguishes approvals, questions, active work and waits", async () => {
  const owner = await restore();
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
  owner.machines = [machine];
  view.machine = "m1";
  machine.sessions = [
    { id: "idle", status: {}, updated: 7 },
    { id: "pin", status: {}, updated: 6 },
    { id: "message", status: {}, updated: 5 },
    { id: "work", status: { running: true }, updated: 4 },
    {
      id: "approval",
      status: { running: true, activeFlags: ["waitingOnApproval"] },
      waiting: 1,
      updated: 1,
    },
    { id: "command", status: { running: true, activeFlags: ["waitingOnCommand"] }, updated: 8 },
    { id: "retry", status: { running: true, activeFlags: ["waitingOnRetry"] }, updated: 9 },
    { id: "scheduled", status: {}, updated: 1 },
    { id: "question", status: {}, waiting: 1, updated: 2 },
  ];
  machine.wakeups = { scheduled: 1, question: 1 };
  await owner.togglePin("m1", "question");
  await owner.markUnread("m1", "question");
  await owner.togglePin("m1", "pin");
  const ids = () => owner.threads.map((row) => row.thread.id);
  await owner.markUnread("m1", "message");
  const first = ["approval", "question", "work", "command", "retry"];
  assert.deepEqual(ids(), [...first, "message", "scheduled", "pin", "idle"]);
  await owner.togglePin("m1", "scheduled");
  assert.deepEqual(ids(), [...first, "scheduled", "message", "pin", "idle"]);
  await owner.markUnread("m1", "scheduled");
  assert.deepEqual(ids(), [
    "approval",
    "question",
    "scheduled",
    "work",
    "command",
    "retry",
    "message",
    "pin",
    "idle",
  ]);
  machine.wakeups = { message: 1 };
  assert.deepEqual(ids(), [
    "approval",
    "question",
    "message",
    "work",
    "scheduled",
    "command",
    "retry",
    "pin",
    "idle",
  ]);
});

test("isThreadUnread flags only explicit unread messages, ignoring timestamp or status changes", () => {
  const base = {
    id: "t1",
    title: "Task",
    updated: 2000,
    status: { running: false, text: "Idle" },
  };
  assert.equal(isThreadUnread(base, undefined), false);
  assert.equal(
    isThreadUnread(base, { machineId: "m1", threadId: "t1", readAt: 2000, stateKey: "idle" }),
    false,
  );
  assert.equal(
    isThreadUnread(base, { machineId: "m1", threadId: "t1", readAt: 1000, stateKey: "idle" }),
    false,
  );
  assert.equal(
    isThreadUnread(base, { machineId: "m1", threadId: "t1", readAt: 2000, stateKey: "running" }),
    false,
  );
  assert.equal(
    isThreadUnread(base, {
      machineId: "m1",
      threadId: "t1",
      unread: true,
      readAt: 5000,
      stateKey: "idle",
    }),
    true,
  );
  assert.equal(threadStateKey({ status: { running: true, text: "Working" } }), "running");
  assert.equal(
    threadStateKey({ status: { running: true, text: "Waiting" }, waiting: 1 }),
    "waiting",
  );
  assert.equal(threadStateKey({ status: { running: false, alert: true, text: "Error" } }), "alert");
});

test("only agent messages mark an unfocused thread unread, and focusing clears it", async (t) => {
  hub.threadStates.clear();
  hub.clearThreadFocus();
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
  machine.sessions = [{ id: "t1", title: "Task", status: { running: false, text: "Idle" } }];
  hub.machines = [machine];
  t.mock.method(Connector.prototype, "connect", () => () => {});
  let notify;
  t.mock.method(machine, "onNotification", (listener) => {
    notify = (method, params) => listener({ method, params });
    return () => {};
  });
  machine.request = async () => ({ data: [] });
  startMachine.call(machine);

  // Non-message notifications must not mark the thread unread.
  notify("thread/wakeups/changed", { nextAt: { t1: 1800000000 } });
  assert.equal(machine.wakeups.t1, 1800000000);
  notify("thread/wakeups/changed", { nextAt: {} });
  assert.equal(machine.wakeups.t1, undefined);
  notify("turn/started", { threadId: "t1", turn: { startedAt: 100 } });
  notify("thread/status/changed", {
    threadId: "t1",
    status: { type: "active", activeFlags: [] },
  });
  notify("item/completed", {
    threadId: "t1",
    item: { id: "cmd-1", type: "commandExecution" },
  });
  notify("turn/completed", { threadId: "t1", turn: { completedAt: 110, items: [] } });
  assert.equal(hub.isUnread("m1", machine.sessions[0]), false);

  // A normal agent message on an unfocused thread marks it unread.
  notify("item/completed", {
    threadId: "t1",
    item: { id: "msg-1", type: "agentMessage", text: "Hello" },
  });
  assert.equal(hub.isUnread("m1", machine.sessions[0]), true);

  // Focusing the thread marks it read.
  hub.focusThread("m1", "t1");
  assert.equal(hub.isUnread("m1", machine.sessions[0]), false);

  // Unfocusing and receiving an async agent message marks it unread again.
  hub.clearThreadFocus();
  notify("item/completed", {
    threadId: "t1",
    item: { id: "msg-2", type: "agentMessage", delivery: "async", text: "Progress update" },
  });
  assert.equal(hub.isUnread("m1", machine.sessions[0]), true);

  // Cleanup singleton state.
  hub.focusThread("m1", "t1");
  hub.threadStates.clear();
  hub.clearThreadFocus();
});

test("All machines interleaves threads by last update and keeps duplicate IDs distinct", async () => {
  const owner = await restore();
  const a = new Machine("Alpha", "https://alpha.example", "fixture", "a");
  const b = new Machine("Beta", "https://beta.example", "fixture", "b");
  owner.machines = [a, b];
  a.sessions = [
    { id: "same", status: {}, started: 30, updated: 32 },
    { id: "old", status: {}, started: 10, updated: 100 },
  ];
  b.sessions = [{ id: "same", status: {}, started: 20, updated: 50 }];
  assert.deepEqual(
    owner.threads.map((row) => owner.threadLink(row)),
    [
      "#machine=a&thread=old&scope=all",
      "#machine=b&thread=same&scope=all",
      "#machine=a&thread=same&scope=all",
    ],
  );
  select("b", "same");
  assert.equal(owner.selected, b);
  assert.equal(owner.threads.length, 3);
  select("a");
  assert.deepEqual(
    owner.threads.map((row) => row.thread.id),
    ["old", "same"],
  );
  select("b");
  assert.deepEqual(
    owner.threads.map((row) => owner.threadLink(row)),
    ["#machine=b&thread=same"],
  );
  select(undefined);
  assert.equal(owner.threads.length, 3);
});

test("Guardian reviewers are internal regardless of threadSource or title", async () => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture");
  const source = { subAgent: { other: "guardian" } };
  machine.request = async () => ({
    data: [
      { ...thread("stored"), source, threadSource: null },
      { ...thread("legacy"), source, threadSource: "subagent" },
      { ...thread("reviewer"), threadSource: "guardian_review" },
      { ...thread("other"), source: { subAgent: { other: "custom" } } },
      { ...thread("user", "Guardian review"), source: "cli" },
    ],
  });
  try {
    await machine.refreshThreads();
    assert.deepEqual(
      machine.sessions.map(({ id }) => id),
      ["other", "user"],
    );
  } finally {
    machine.close();
  }
});

function thread(id, name = id) {
  return { id, name, status: { type: "idle" } };
}

test("the sidebar keeps the last update distinct from creation across partial refreshes", async () => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture");
  const item = { ...thread("first"), createdAt: 100, updatedAt: 450 };
  machine.request = async () => ({ data: [item, thread("second")] });
  try {
    await machine.refreshThreads();
    assert.equal(machine.sessions[0].started, 100_000);
    assert.equal(machine.sessions[0].updated, 450_000);
    assert.equal(machine.sessions[1].updated, undefined);
    delete item.updatedAt;
    await machine.refreshThreads();
    assert.equal(machine.sessions[0].updated, 450_000);
  } finally {
    machine.close();
  }
});

test("sidebar pages publish in order without clearing the old tail before completion", async () => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture");
  const replies = [Promise.withResolvers(), Promise.withResolvers(), Promise.withResolvers()];
  const requests = replies.map(() => Promise.withResolvers());
  let page = 0;
  const ids = () => machine.sessions?.map(({ id }) => id);
  machine.request = async () => ({ data: [thread("old-first"), thread("old-tail")] });
  try {
    await machine.refreshThreads();
    machine.request = (_method, params) => {
      const index = page++;
      requests[index].resolve(params.cursor);
      return replies[index].promise;
    };
    const refresh = machine.refreshThreads();
    assert.equal(await requests[0].promise, undefined);
    assert.deepEqual(ids(), ["old-first", "old-tail"]);

    replies[0].resolve({ data: [thread("first")], nextCursor: "middle" });
    assert.equal(await requests[1].promise, "middle");
    assert.deepEqual(ids(), ["first", "old-first", "old-tail"]);

    replies[1].resolve({ data: [thread("first"), thread("old-tail")], nextCursor: "last" });
    assert.equal(await requests[2].promise, "last");
    assert.deepEqual(ids(), ["first", "old-tail", "old-first"]);

    replies[2].resolve({ data: [thread("last")] });
    await refresh;
    assert.deepEqual(ids(), ["first", "old-tail", "last"]);
  } finally {
    machine.close();
  }
});

test("live sidebar changes take precedence over an in-flight thread list", async (t) => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture");
  const first = Promise.withResolvers();
  const tail = Promise.withResolvers();
  const tailRequested = Promise.withResolvers();
  t.mock.method(Connector.prototype, "connect", () => () => {});
  let notify;
  t.mock.method(machine, "onNotification", (listener) => {
    notify = (method, params) => listener({ method, params });
    return () => {};
  });
  machine.request = (_method, { cursor }) => {
    if (!cursor) return first.promise;
    tailRequested.resolve();
    return tail.promise;
  };
  try {
    startMachine.call(machine);
    const refresh = machine.refreshThreads();
    notify("thread/name/updated", {
      threadId: "first",
      threadName: "New name",
      threadDescription: "Searchable thread summary",
    });
    notify("thread/status/changed", {
      threadId: "first",
      status: { type: "active", activeFlags: ["waitingOnUserInput"] },
    });
    notify("thread/started", { thread: thread("started", "Live title") });
    notify("thread/settings/updated", { threadId: "started", threadSettings: { cwd: "/new" } });
    assert.equal(machine.sessions.find((item) => item.id === "started").workspace, "/new");
    notify("thread/deleted", { threadId: "deleted" });
    first.resolve({ data: [thread("first"), thread("archived")], nextCursor: "tail" });
    await tailRequested.promise;
    assert.deepEqual(
      machine.sessions.map(({ id, title, description, waiting }) => [
        id,
        title,
        description,
        waiting,
      ]),
      [
        ["started", "Live title", undefined, undefined],
        ["first", "New name", "Searchable thread summary", 1],
        ["archived", "archived", undefined, undefined],
      ],
    );

    notify("turn/started", { threadId: "first", turn: { startedAt: 340 } });
    assert.equal(machine.sessions.find((item) => item.id === "first").updated, 340_000);
    notify("turn/completed", { threadId: "first", turn: { completedAt: 348 } });
    notify("thread/archived", { threadId: "archived" });
    notify("thread/status/changed", { threadId: "archived", status: { type: "idle" } });
    notify("thread/status/changed", { threadId: "first", status: { type: "idle" } });
    notify("thread/started", { thread: thread("absent") });
    tail.resolve({
      data: [thread("deleted"), { ...thread("started", "Old title"), updatedAt: 324 }],
    });
    await refresh;
    assert.equal(machine.sessions.find((item) => item.id === "first").updated, 348_000);
    assert.equal(machine.sessions.find((item) => item.id === "started").updated, 324_000);
    assert.equal(machine.sessions.find((item) => item.id === "started").workspace, "/new");
    assert.deepEqual(
      machine.sessions.map(({ id, title, status, waiting }) => [id, title, status.text, waiting]),
      [
        ["absent", "absent", "Idle", undefined],
        ["first", "New name", "Idle", undefined],
        ["started", "Live title", "Idle", undefined],
      ],
    );
  } finally {
    machine.close();
  }
});

test("a replaced or closed sidebar refresh cannot publish or request its next page", async () => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture");
  const requests = [];
  machine.request = (_method, _params, { signal } = {}) => {
    const reply = Promise.withResolvers();
    requests.push({ signal, reply });
    if (requests.length > 3) reply.resolve({ data: [] });
    return reply.promise;
  };
  try {
    const stale = machine.refreshThreads();
    const newest = machine.refreshThreads();
    assert.equal(requests[0].signal.aborted, true);
    requests[1].reply.resolve({ data: [thread("newest")] });
    await newest;

    const closed = machine.refreshThreads();
    machine.close();
    assert.equal(requests[2].signal.aborted, true);
    requests[0].reply.resolve({ data: [thread("superseded")], nextCursor: "stale" });
    requests[2].reply.resolve({ data: [thread("closed")], nextCursor: "stale" });
    await Promise.all([stale, closed]);
    assert.equal(requests.length, 3);
    assert.deepEqual(
      machine.sessions.map(({ id }) => id),
      ["newest"],
    );
  } finally {
    machine.close();
  }
});

test("machines, identities, replacements and removals survive fresh hubs", async () => {
  const owner = await restore();
  assert.equal(await owner.add(" Alpha ", "https://alpha.example/", " alpha-token "), undefined);
  assert.equal(await owner.add("Beta", "https://beta.example", "beta-token"), undefined);
  const [alpha, beta] = owner.machines;
  assert.equal(serverRecords.size, 2, "added machines must be persisted on the server");
  const records = [...serverRecords.values()];
  assert.deepEqual(records, [
    { id: alpha.id, label: "Alpha", endpoint: "https://alpha.example", token: "alpha-token" },
    { id: beta.id, label: "Beta", endpoint: "https://beta.example", token: "beta-token" },
  ]);
  const address = location.hash;
  const reloaded = await restore();
  assert.equal(reloaded.selected.id, beta.id);
  assert.equal(location.hash, address);
  assert.deepEqual(
    reloaded.machines.map((machine) => machine.saved()),
    records,
  );
  assert.deepEqual(started, [alpha.id, beta.id, alpha.id, beta.id]);

  assert.equal(await reloaded.authorize(alpha.id, " replacement-token "), undefined);
  const rotated = await restore();
  assert.equal(rotated.machines[0].saved().token, "replacement-token");
  await rotated.remove(alpha.id);
  assert.equal(rotated.selected.id, beta.id);
  assert.deepEqual(
    (await restore()).machines.map((machine) => machine.saved()),
    [records[1]],
  );
  await rotated.remove(beta.id);
  assert.equal(view.machine, undefined);
  assert.deepEqual((await restore()).machines, []);
});

test("storage failures warn without blocking current-page connection changes", async () => {
  blockedRead = blockedWrite = true;
  const owner = await restore();
  assert.match(owner.storageError, /could not be read/);
  assert.equal(await owner.add("Alpha", "https://alpha.example", "alpha-token"), undefined);
  const [alpha] = owner.machines;
  assert.deepEqual(started, [alpha.id]);
  assert.match(owner.storageError, /could not be saved/);
  assert.equal(await owner.authorize(alpha.id, "replacement-token"), undefined);
  assert.equal(alpha.saved().token, "replacement-token");
  await owner.remove(alpha.id);
  assert.deepEqual(owner.machines, []);
  assert.match(owner.storageError, /older machines or tokens/);
  blockedRead = blockedWrite = false;
  await owner.add("Beta", "https://beta.example", "beta-token");
  assert.match(
    owner.storageError,
    /could not be saved/,
    "another machine's save cannot hide a failure",
  );
  assert.equal((await restore()).machines[0].label, "Beta");
});

test("invalid storage is reported while valid machine records still reconnect", async () => {
  const valid = { id: "alpha", label: "Alpha", endpoint: "https://alpha.example", token: "token" };
  rawServerPayload = JSON.stringify({
    machines: [
      null,
      {},
      { ...valid, id: "bad-url", endpoint: "javascript:invalid" },
      { ...valid, id: "bad-token", token: "" },
      { ...valid, id: 42 },
      valid,
    ],
  });
  const owner = await restore();
  assert.deepEqual(
    owner.machines.map((machine) => machine.saved()),
    [valid],
  );
  assert.deepEqual(started, [valid.id]);
  assert.match(owner.storageError, /could not be restored/);
  assert.equal(serverRecords.size, 0, "restoration does not rewrite saved data");
});

test("refused additions and token replacements leave saved machines unchanged", async () => {
  const owner = await restore();
  await owner.add("Alpha", "https://alpha.example", "alpha-token");
  const saved = [...serverRecords.entries()];
  assert.match(await owner.add("", "https://beta.example", "beta-token"), /label/);
  assert.match(await owner.authorize(owner.machines[0].id, "invalid token"), /token/);
  assert.deepEqual([...serverRecords.entries()], saved);
  assert.equal(owner.machines[0].saved().token, "alpha-token");
});

test("stale pages cannot overwrite unrelated removals or token replacements", async () => {
  const first = await restore();
  await first.add("Alpha", "https://alpha.example", "alpha-token");
  await first.add("Beta", "https://beta.example", "beta-token");
  const [alpha, beta] = first.machines;
  const second = await restore();
  await first.remove(alpha.id);
  await first.authorize(beta.id, "replacement-token");
  await second.add("Gamma", "https://gamma.example", "gamma-token");
  const fresh = await restore();
  assert.equal(
    fresh.machines.find((machine) => machine.id === alpha.id),
    undefined,
  );
  assert.equal(
    fresh.machines.find((machine) => machine.id === beta.id).saved().token,
    "replacement-token",
  );
  assert.deepEqual(
    fresh.machines.map((machine) => machine.label),
    ["Beta", "Gamma"],
  );
});

test("unarchive reconciles one thread in order without rescanning unrelated pages", async (t) => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture");
  t.mock.method(Connector.prototype, "connect", () => () => {});
  let notify;
  t.mock.method(machine, "onNotification", (listener) => {
    notify = (method, params) => listener({ method, params });
    return () => {};
  });
  const all = Array.from({ length: 10 }, (_, idx) => {
    const n = 10 - idx;
    return {
      id: `t-${n}`,
      name: `Thread ${n}`,
      createdAt: n * 10,
      updatedAt: n * 10,
      status: { type: "idle" },
    };
  });
  const requests = [];
  let pendingUnarchive;
  machine.request = async (method, params) => {
    assert.equal(method, "thread/list");
    requests.push(params);
    if (params.includedThreadIds?.length) {
      const id = params.includedThreadIds[0];
      if (pendingUnarchive) {
        const deferred = pendingUnarchive;
        pendingUnarchive = undefined;
        return deferred.promise;
      }
      return { data: all.filter((item) => item.id === id), nextCursor: null };
    }
    const page = Number(params.cursor ?? 0);
    const start = page * 2;
    return {
      data: all.slice(start, start + 2),
      nextCursor: start + 2 < all.length ? String(page + 1) : null,
    };
  };
  try {
    startMachine.call(machine);
    await machine.refreshThreads();
    assert.equal(requests.length, 5);
    assert.deepEqual(
      machine.sessions.map(({ id }) => id),
      all.map(({ id }) => id),
    );

    notify("thread/archived", { threadId: "t-6" });
    assert.equal(
      machine.sessions.some(({ id }) => id === "t-6"),
      false,
    );

    const beforeUnarchive = requests.length;
    notify("thread/unarchived", { threadId: "t-6" });
    await new Promise(setImmediate);
    assert.equal(requests.length - beforeUnarchive, 1);
    assert.deepEqual(requests.at(-1).includedThreadIds, ["t-6"]);
    assert.equal(requests.at(-1).limit, 1);
    assert.deepEqual(
      machine.sessions.map(({ id }) => id),
      all.map(({ id }) => id),
    );

    // A re-archive while the unarchive lookup is in flight must win.
    notify("thread/archived", { threadId: "t-6" });
    const deferred = Promise.withResolvers();
    pendingUnarchive = deferred;
    notify("thread/unarchived", { threadId: "t-6" });
    notify("thread/archived", { threadId: "t-6" });
    deferred.resolve({ data: [all.find((item) => item.id === "t-6")], nextCursor: null });
    await new Promise(setImmediate);
    assert.equal(
      machine.sessions.some(({ id }) => id === "t-6"),
      false,
    );
  } finally {
    machine.close();
  }
});

test("reconnect syncs changed and archived threads without rescanning unchanged pages", async (t) => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture");
  let onOpen;
  t.mock.method(Connector.prototype, "connect", (_onState, open) => {
    onOpen = open;
    return () => {};
  });
  let activeThreads = Array.from({ length: 10 }, (_, idx) => {
    const n = 10 - idx;
    return {
      id: `t-${n}`,
      name: `Thread ${n}`,
      createdAt: n * 10,
      updatedAt: n * 10,
      status: { type: "idle" },
    };
  });
  let archivedThreads = [];
  const requests = [];
  machine.request = async (method, params) => {
    assert.equal(method, "thread/list");
    requests.push(params);
    const source = params.archived ? archivedThreads : activeThreads;
    const sorted =
      params.sortKey === "updated_at"
        ? source.toSorted((a, b) => b.updatedAt - a.updatedAt)
        : source.toSorted((a, b) => b.createdAt - a.createdAt);
    const page = Number(params.cursor ?? 0);
    const start = page * 2;
    return {
      data: sorted.slice(start, start + 2),
      nextCursor: start + 2 < sorted.length ? String(page + 1) : null,
    };
  };
  try {
    startMachine.call(machine);
    onOpen({});
    await new Promise((r) => setTimeout(r, 15));
    const initialRpcs = requests.length;
    assert.equal(initialRpcs, 5);
    assert.equal(machine.sessions.length, 10);

    // Changes missed while disconnected: one new thread, one renamed old thread, one archived thread.
    archivedThreads = [{ ...activeThreads.find((item) => item.id === "t-2"), updatedAt: 111 }];
    activeThreads = [
      { id: "t-11", name: "Thread 11", createdAt: 110, updatedAt: 115, status: { type: "idle" } },
      ...activeThreads
        .filter((item) => item.id !== "t-2")
        .map((item) => (item.id === "t-3" ? { ...item, name: "Renamed 3", updatedAt: 112 } : item)),
    ];

    assert.ok(
      requests.every((params) => params.compact === true),
      "expected initial thread/list requests to pass compact: true",
    );
    const beforeReconnect = requests.length;
    onOpen({});
    await new Promise((r) => setTimeout(r, 15));
    const reconnectRequests = requests.slice(beforeReconnect);
    const reconnectRpcs = reconnectRequests.length;
    assert.ok(
      reconnectRequests.every((params) => params.compact === true && params.updatedAfter === 100),
      "expected incremental thread/list requests to pass compact: true and updatedAfter watermark",
    );
    assert.ok(
      reconnectRpcs < initialRpcs,
      `expected reconnect RPCs (${reconnectRpcs}) < initial full-scan RPCs (${initialRpcs})`,
    );
    assert.equal(reconnectRpcs, 3); // 2 updated_at non-archived pages (3 changed + watermark hit) + 1 archived page
    assert.deepEqual(
      machine.sessions.map(({ id }) => id),
      ["t-11", "t-10", "t-9", "t-8", "t-7", "t-6", "t-5", "t-4", "t-3", "t-1"],
    );
    assert.equal(machine.sessions.find(({ id }) => id === "t-3").title, "Renamed 3");
    assert.equal(machine.sessions.find(({ id }) => id === "t-3").updated, 112_000);

    // Second reconnect with no changes stops on the first page (1 non-archived + 1 archived = 2 RPCs).
    const beforeQuietReconnect = requests.length;
    onOpen({});
    await new Promise((r) => setTimeout(r, 15));
    assert.equal(requests.length - beforeQuietReconnect, 2);
  } finally {
    machine.close();
  }
});

test("only current list failures mark a machine stale until a successful retry", async () => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture");
  try {
    machine.request = async () => ({ data: [thread("saved")] });
    await machine.refreshThreads();
    machine.request = async () => {
      throw new Error("list failed");
    };
    await machine.refreshThreads();
    assert.equal(machine.listError, true);
    assert.equal(machine.refreshing, false);
    assert.equal(machine.sessions[0].id, "saved");
    const old = Promise.withResolvers();
    const next = Promise.withResolvers();
    machine.request = () => old.promise;
    const stale = machine.refreshThreads();
    machine.request = () => next.promise;
    const newest = machine.refreshThreads();
    old.reject(new Error("superseded"));
    await stale;
    assert.equal(machine.refreshing, true);
    next.resolve({ data: [] });
    await newest;
    assert.equal(machine.listError, false);
    assert.equal(machine.refreshing, false);
    assert.deepEqual(machine.sessions, []);
  } finally {
    machine.close();
  }
});

test("removing a selected machine never redirects to another saved machine", async () => {
  const owner = await restore();
  await owner.add("Alpha", "https://alpha.example", "fixture");
  await owner.add("Beta", "https://beta.example", "fixture");
  await owner.remove(owner.selected.id);
  assert.equal(owner.machines.length, 1);
  assert.equal(owner.selected, undefined);
  assert.equal(view.machine, undefined);
  assert.equal(view.newThread, false);
});

test("untitled thread provisional titles preserve literal symbols like C#", async () => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture");
  try {
    machine.request = async () => ({
      data: [
        {
          ...thread("csharp"),
          name: null,
          preview: "# Fix C# parser for a > b.",
        },
      ],
    });
    await machine.refreshThreads();
    assert.equal(machine.sessions[0].title, "Fix C# parser for a > b");
  } finally {
    machine.close();
  }
});

test("New thread lists profiles, scopes model/list, and createSession forwards profile", async () => {
  const owner = await restore();
  const machine = new Machine("Alpha", "https://alpha.example", "fixture");
  const calls = [];
  try {
    machine.request = async (method, params) => {
      calls.push([method, params]);
      if (method === "profile/list") {
        return {
          data: [
            { id: null, providerId: "openai", baseUrl: null, isDefault: false },
            {
              id: "juniper",
              providerId: "juniper",
              baseUrl: "https://juniper.example/v1",
              isDefault: true,
            },
          ],
        };
      }
      if (method === "model/list") {
        return {
          data: [
            {
              id: "sprout-standard",
              model: "sprout-standard",
              displayName: "Sprout",
              isDefault: true,
            },
          ],
        };
      }
      if (method === "thread/start") {
        return { thread: thread("new") };
      }
      throw new Error("unexpected " + method);
    };
    const { signal } = new AbortController();
    const selection = await owner.startProfiles(machine, undefined, signal);
    assert.equal(selection.profile, "juniper");
    const options = await owner.startModels(machine, selection.profile, signal);
    assert.equal(options.defaultModel, "sprout-standard");
    assert.deepEqual(calls, [
      ["profile/list", {}],
      ["model/list", { includeHidden: false, profile: "juniper" }],
    ]);

    const created = await owner.createSession(
      { workspace: "/src", profile: "juniper", model: "sprout-standard" },
      machine,
    );
    assert.equal("error" in created, false);
    assert.deepEqual(calls[2], [
      "thread/start",
      { cwd: "/src", profile: "juniper", model: "sprout-standard" },
    ]);
    assert.equal(machine.cachedProfiles?.length, 2);
    assert.equal(machine.cachedModels.get("juniper")?.defaultModel, "sprout-standard");
    const restored = await owner.startProfiles(machine, "", signal);
    assert.equal(restored.profile, "");
    machine.request = async () => {
      throw new TransportError("Unavailable", "refused");
    };
    assert.deepEqual(await owner.startProfiles(machine, undefined, signal), {
      error: "Unavailable",
    });
    for (const rpc of [
      { code: -32601, message: "Unknown method" },
      {
        code: -32000,
        message: "Requires local authority",
        data: { status: 403, outcome: "not_admitted" },
      },
    ]) {
      machine.request = async () => {
        throw new TransportError(rpc.message, "refused", rpc.data?.status, rpc);
      };
      assert.deepEqual(await owner.startProfiles(machine, undefined, signal), {
        profiles: [],
        profile: "",
      });
    }
  } finally {
    machine.close();
  }
});

test("background syncThreads discovers out-of-band threads silently and respects cooldown", async () => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture");
  try {
    let rows = [
      { ...thread("t-2", "Second"), updatedAt: 200 },
      { ...thread("t-1", "First"), updatedAt: 100 },
    ];
    const requests = [];
    machine.connection = "open";
    machine.request = async (method, params) => {
      requests.push({ method, params });
      if (params?.archived) return { data: [] };
      return { data: rows };
    };

    await machine.refreshThreads();
    assert.deepEqual(
      machine.sessions.map(({ id }) => id),
      ["t-2", "t-1"],
    );

    // Within cooldown window, syncThreads does nothing.
    const afterInitial = requests.length;
    await machine.syncThreads(60_000);
    assert.equal(requests.length, afterInitial);

    // An external process (e.g. headless) writes a newer thread into storage.
    rows = [{ ...thread("t-3", "Plane fork adoption"), updatedAt: 300 }, ...rows];
    const syncPromise = machine.syncThreads(0);
    assert.equal(machine.refreshing, false);
    await syncPromise;
    assert.deepEqual(
      machine.sessions.map(({ id }) => id),
      ["t-3", "t-2", "t-1"],
    );
    assert.equal(machine.listError, false);

    // Transient errors during silent background sync do not mark the list failed.
    machine.request = async () => {
      throw new Error("transient poll error");
    };
    await machine.syncThreads(0);
    assert.equal(machine.listError, false);
    assert.equal(machine.refreshing, false);

    // Skips when disconnected.
    let called = false;
    machine.connection = "lost";
    machine.request = async () => {
      called = true;
      return { data: [] };
    };
    await machine.syncThreads(0);
    assert.equal(called, false);
  } finally {
    machine.close();
  }
});

test("background sync retains live unmaterialized pinned threads until persisted", async (t) => {
  const owner = await restore();
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
  owner.machines = [machine];
  t.mock.method(Connector.prototype, "connect", () => () => {});
  let notify;
  t.mock.method(machine, "onNotification", (listener) => {
    notify = (method, params) => listener({ method, params });
    return () => {};
  });
  let rows = [{ ...thread("t-1", "Existing"), createdAt: 100, updatedAt: 100 }];
  machine.connection = "open";
  machine.request = async (method, params) => {
    assert.equal(method, "thread/list");
    if (params?.archived) return { data: [] };
    if (params?.includedThreadIds?.length) {
      const wanted = new Set(params.includedThreadIds);
      return { data: rows.filter((item) => wanted.has(item.id)) };
    }
    return {
      data: rows.toSorted((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0)),
    };
  };
  try {
    startMachine.call(machine);
    await machine.refreshThreads();
    select("m1", "t-new");

    // Start a new thread, send a turn, pin it, then switch away before SQLite materializes it.
    notify("thread/started", {
      thread: {
        id: "t-new",
        name: null,
        preview: "",
        createdAt: 200,
        updatedAt: 200,
        status: { type: "idle" },
      },
    });
    notify("thread/status/changed", {
      threadId: "t-new",
      status: { type: "active", activeFlags: [] },
    });
    await owner.togglePin("m1", "t-new");
    select("m1", "t-1");

    // Background sync runs while SQLite still excludes t-new (empty preview / unmaterialized).
    await machine.syncThreads(0);
    assert.deepEqual(
      owner.threads.map((r) => r.thread.id),
      ["t-new", "t-1"],
    );
    assert.equal(owner.isPinned("m1", "t-new"), true);

    // Another thread updates ahead of t-new before t-new finishes materializing.
    rows = [
      { ...thread("t-2", "Other"), createdAt: 250, updatedAt: 250 },
      { ...thread("t-1", "Existing"), createdAt: 100, updatedAt: 100 },
    ];
    await machine.syncThreads(0);
    assert.deepEqual(
      owner.threads.map((r) => r.thread.id),
      ["t-new", "t-2", "t-1"],
    );

    // Once materialized (even with updatedAt behind the watermark), sync merges it cleanly.
    rows = [
      { ...thread("t-2", "Other"), createdAt: 250, updatedAt: 250 },
      {
        id: "t-new",
        name: null,
        preview: "First user message",
        createdAt: 200,
        updatedAt: 200,
        status: { type: "active", activeFlags: [] },
      },
      { ...thread("t-1", "Existing"), createdAt: 100, updatedAt: 100 },
    ];
    await machine.syncThreads(0);
    assert.deepEqual(
      owner.threads.map((r) => [r.thread.id, r.thread.title]),
      [
        ["t-new", "First user message"],
        ["t-2", "Other"],
        ["t-1", "Existing"],
      ],
    );

    // After persistence is confirmed, external deletion of an active thread is still observed.
    rows = rows.filter((item) => item.id !== "t-new");
    await machine.syncThreads(0);
    assert.deepEqual(
      owner.threads.map((r) => r.thread.id),
      ["t-2", "t-1"],
    );
  } finally {
    machine.close();
  }
});

test("full refresh retains live unmaterialized threads started on an empty machine", async (t) => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
  t.mock.method(Connector.prototype, "connect", () => () => {});
  let notify;
  t.mock.method(machine, "onNotification", (listener) => {
    notify = (method, params) => listener({ method, params });
    return () => {};
  });
  let rows = [];
  machine.connection = "open";
  machine.request = async () => ({ data: rows });
  try {
    startMachine.call(machine);
    await machine.refreshThreads();
    assert.deepEqual(machine.sessions, []);

    notify("thread/started", {
      thread: {
        id: "t-first",
        name: null,
        preview: "",
        createdAt: 300,
        updatedAt: 300,
        status: { type: "idle" },
      },
    });
    // #lastUpdatedAt is still undefined, so syncThreads falls back to refreshThreads(true).
    await machine.syncThreads(0);
    assert.deepEqual(
      machine.sessions.map(({ id }) => id),
      ["t-first"],
    );

    notify("thread/archived", { threadId: "t-first" });
    await machine.syncThreads(0);
    assert.deepEqual(machine.sessions, []);
  } finally {
    machine.close();
  }
});

test("connecting a machine fetches initial rate limits without aborting itself and clears loading", async (t) => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
  let onState;
  let onOpen;
  t.mock.method(Connector.prototype, "connect", (state, open) => {
    onState = state;
    onOpen = open;
    return () => {};
  });
  storageValues.clear();
  let rateLimitCalls = 0;
  let rateLimitParams;
  let abortedDuringCall = false;
  const responseGate = Promise.withResolvers();
  machine.request = async (method, params, options) => {
    if (method === "thread/list") return { data: [], nextCursor: null };
    if (method === "account/rateLimits/read") {
      rateLimitCalls += 1;
      rateLimitParams = params;
      const signal = options?.signal;
      if (signal?.aborted) {
        abortedDuringCall = true;
        throw new TransportError("Canceled", "canceled");
      }
      return await new Promise((resolve, reject) => {
        const onAbort = () => {
          abortedDuringCall = true;
          reject(new TransportError("Canceled", "canceled"));
        };
        signal?.addEventListener("abort", onAbort, { once: true });
        responseGate.promise.then((value) => {
          signal?.removeEventListener("abort", onAbort);
          resolve(value);
        }, reject);
      });
    }
    throw new Error(`unexpected method: ${method}`);
  };
  try {
    startMachine.call(machine);
    onState("open");
    onOpen({});
    assert.equal(rateLimitCalls, 1);
    assert.equal(
      abortedDuringCall,
      false,
      "initial account/rateLimits/read must not be aborted by startRateLimitsPolling",
    );
    assert.equal(machine.rateLimitsLoading, true);

    responseGate.resolve({
      rateLimits: {
        limitId: "codex",
        limitName: "Codex",
        normalModelSlug: null,
        primary: { usedPercent: 20, windowDurationMins: 300, resetsAt: 1_770_000_000 },
        secondary: null,
        credits: null,
        individualLimit: null,
        spendControlReached: null,
        planType: null,
        rateLimitReachedType: null,
      },
      rateLimitsByLimitId: null,
    });
    await new Promise((r) => setTimeout(r, 10));
    assert.deepEqual(rateLimitParams, { excludeResetCreditDetails: true });
    assert.equal(machine.rateLimitsLoading, false);
    assert.equal(machine.rateLimits?.primary?.usedPercent, 20);

    // Reloading a Machine with the same id immediately hydrates cached usage without skeleton.
    const reloaded = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
    assert.equal(reloaded.rateLimits?.primary?.usedPercent, 20);
    assert.equal(reloaded.rateLimitsLoading, false);
    reloaded.authorize("new-token");
    assert.equal(reloaded.rateLimits, undefined);
    reloaded.close();
  } finally {
    storageValues.clear();
    machine.close();
  }
});

test("unsupported account/rateLimits/read clears loading instead of leaving skeleton stuck", async (t) => {
  storageValues.clear();
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
  let onState;
  let onOpen;
  t.mock.method(Connector.prototype, "connect", (state, open) => {
    onState = state;
    onOpen = open;
    return () => {};
  });
  let rejectedAsUnsupported = false;
  machine.request = async (method, _params, options) => {
    if (method === "thread/list") return { data: [], nextCursor: null };
    if (method === "account/rateLimits/read") {
      await Promise.resolve();
      if (options?.signal?.aborted) throw new TransportError("Canceled", "canceled");
      rejectedAsUnsupported = true;
      throw new TransportError("Method not found", "refused", undefined, {
        code: -32601,
        message: "Method not found",
      });
    }
    throw new Error(`unexpected method: ${method}`);
  };
  try {
    startMachine.call(machine);
    onState("open");
    onOpen({});
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(rejectedAsUnsupported, true);
    assert.equal(machine.rateLimitsLoading, false);
    assert.equal(machine.rateLimits, undefined);
  } finally {
    machine.close();
  }
});

test("ACP quota fetch on connect and agent ready is not aborted by polling and clears loading", async (t) => {
  storageValues.clear();
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
  let onState;
  let onOpen;
  let onNotification;
  t.mock.method(AcpConnector.prototype, "connect", (state, open) => {
    onState = state;
    onOpen = open;
    return () => {};
  });
  t.mock.method(AcpConnector.prototype, "onNotification", (listener) => {
    onNotification = listener;
    return () => {};
  });
  t.mock.method(AcpConnector.prototype, "request", async () => ({ sessions: [] }));
  let usageCalls = 0;
  let abortedDuringCall = false;
  let gate = Promise.withResolvers();
  t.mock.method(AcpConnector.prototype, "fetchAgentUsage", async (_agentId, _refresh, signal) => {
    usageCalls += 1;
    const currentGate = gate;
    if (signal?.aborted) {
      abortedDuringCall = true;
      throw new TransportError("Canceled", "canceled");
    }
    return await new Promise((resolve, reject) => {
      const onAbort = () => {
        abortedDuringCall = true;
        reject(new TransportError("Canceled", "canceled"));
      };
      signal?.addEventListener("abort", onAbort, { once: true });
      currentGate.promise.then((value) => {
        signal?.removeEventListener("abort", onAbort);
        resolve(value);
      }, reject);
    });
  });

  const acpState = new AcpMachineState(machine);
  try {
    acpState.start();
    onState("open");
    onOpen({ agents: [{ id: "agy", label: "Antigravity", kind: "agy", ready: true }] });
    assert.equal(usageCalls, 1);
    assert.equal(
      abortedDuringCall,
      false,
      "initial bridge/agent/usage must not be aborted by startUsagePolling",
    );
    assert.equal(acpState.agentUsageLoading, true);

    gate.resolve({
      agents: [
        {
          agentId: "agy",
          label: "Antigravity",
          kind: "agy",
          updatedAt: 1_000,
          groups: [
            {
              id: "gemini-models",
              name: "Gemini Models",
              windows: [{ label: "5h", usedPercent: 43, resetsAt: 1_770_000_000 }],
            },
          ],
        },
      ],
    });
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(acpState.agentUsageLoading, false);
    assert.equal(acpState.agentUsage.get("agy")?.groups[0]?.windows[0]?.usedPercent, 43);

    // Agent becoming ready via bridge/agent/status should also fetch without aborting itself.
    gate = Promise.withResolvers();
    acpState.agentUsage.clear();
    onNotification({
      method: "bridge/agent/status",
      params: { agent: { id: "agy", label: "Antigravity", kind: "agy", ready: true } },
    });
    assert.equal(usageCalls, 2);
    assert.equal(
      abortedDuringCall,
      false,
      "status-triggered bridge/agent/usage must not be aborted by startUsagePolling",
    );
    gate.resolve({ agents: [] });
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(acpState.agentUsageLoading, false);
  } finally {
    acpState.close();
    machine.close();
  }
});

test("Gemini alone subscribes to usage and a late read cannot replace a newer push", async (t) => {
  storageValues.clear();
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
  const agent = { id: "gemini", label: "Gemini", kind: "gemini", ready: true };
  let onOpen;
  let notify;
  t.mock.method(AcpConnector.prototype, "connect", (state, open) => {
    onOpen = () => {
      state("open");
      open({ agents: [agent] });
    };
    return () => {};
  });
  t.mock.method(AcpConnector.prototype, "onNotification", (listener) => {
    notify = listener;
    return () => {};
  });
  t.mock.method(AcpConnector.prototype, "request", async () => ({ sessions: [] }));
  const read = Promise.withResolvers();
  const fetchUsage = t.mock.method(AcpConnector.prototype, "fetchAgentUsage", () => read.promise);
  const state = new AcpMachineState(machine);
  try {
    state.start();
    onOpen();
    assert.equal(fetchUsage.mock.callCount(), 1);
    notify({ method: "bridge/agent/status", params: { agent } });
    assert.equal(fetchUsage.mock.callCount(), 2);
    const snap = (updatedAt, usedPercent) => ({
      agentId: agent.id,
      kind: agent.kind,
      label: agent.label,
      updatedAt,
      groups: [{ id: "a", name: "a", windows: [{ label: "5h", usedPercent }] }],
    });
    notify({ method: "bridge/agent/usage", params: snap(2, 100) });
    read.resolve({ agents: [snap(1, 1)] });
    await read.promise;
    assert.equal(state.agentUsage.get(agent.id).groups[0].windows[0].usedPercent, 100);
  } finally {
    state.close();
    machine.close();
  }
});

test("unsupported ACP bridge/agent/usage clears loading instead of leaving skeleton stuck", async (t) => {
  storageValues.clear();
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
  let onState;
  let onOpen;
  t.mock.method(AcpConnector.prototype, "connect", (state, open) => {
    onState = state;
    onOpen = open;
    return () => {};
  });
  t.mock.method(AcpConnector.prototype, "onNotification", () => () => {});
  t.mock.method(AcpConnector.prototype, "request", async () => ({ sessions: [] }));
  let rejectedAsUnsupported = false;
  t.mock.method(AcpConnector.prototype, "fetchAgentUsage", async (_agentId, _refresh, signal) => {
    await Promise.resolve();
    if (signal?.aborted) throw new TransportError("Canceled", "canceled");
    rejectedAsUnsupported = true;
    throw new TransportError("Method not found", "refused", undefined, {
      code: -32601,
      message: "Method not found",
    });
  });

  const acpState = new AcpMachineState(machine);
  try {
    acpState.start();
    onState("open");
    onOpen({ agents: [{ id: "agy", label: "Antigravity", kind: "agy", ready: true }] });
    await new Promise((r) => setTimeout(r, 10));
    assert.equal(rejectedAsUnsupported, true);
    assert.equal(acpState.agentUsageLoading, false);
    assert.equal(acpState.agentUsage.size, 0);
  } finally {
    acpState.close();
    machine.close();
  }
});

test("opening a pinned Gemini thread keeps it pinned until Gemini unpins it", async (t) => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "gemini-host");
  const state = new AcpMachineState(machine);
  state.connection = "open";
  state.agents = [{ id: "gemini", label: "Gemini", kind: "gemini", ready: true }];
  acp.machines.set(machine.id, state);
  t.after(() => acp.machines.delete(machine.id));

  const summary = { sessionId: "chat", _meta: { pinned: true } };
  let sessions = [summary];
  t.mock.method(AcpConnector.prototype, "request", async (method) => {
    if (method === "session/list") return { sessions };
    if (method === "bridge/session/snapshot") return { attached: true, items: [] };
    throw new Error(method);
  });
  function checkPin(expected) {
    const rows = acp.listedRows([machine]);
    assert.deepEqual(
      rows.map((row) => row.sessionId),
      ["chat"],
    );
    assert.equal(hub.isPinned(machine.id, rows[0].stateId, rows[0].pinned), expected);
  }

  await state.refreshSessions(true);
  checkPin(true);
  const session = await state.attachSession("gemini", "chat");
  assert.equal(session.attached, true);
  checkPin(true);

  sessions = [];
  await state.refreshSessions(true);
  checkPin(true);

  sessions = [{ sessionId: "chat", _meta: { pinned: false } }];
  await state.refreshSessions(true);
  checkPin(false);
});

test("ACP wake-ups, pins and unanswered questions rank with native activity", async (t) => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "mixed");
  const state = new AcpMachineState(machine);
  state.connection = "open";
  state.agents = [{ id: "gemini", label: "Gemini", kind: "gemini", ready: true }];
  acp.machines.set(machine.id, state);
  t.after(() => acp.machines.delete(machine.id));
  t.mock.method(AcpConnector.prototype, "request", async () => ({ attached: true, items: [] }));
  let notify;
  t.mock.method(AcpConnector.prototype, "onNotification", (listener) => {
    notify = listener;
    return () => {};
  });
  t.mock.method(AcpConnector.prototype, "connect", () => () => {});
  state.start();
  await state.attachSession("gemini", "chat");
  const native = { owner: machine, thread: { id: "native", status: {} } };
  await hub.markUnread(machine.id, "native");
  await hub.togglePin(machine.id, "acp:gemini:chat");
  const first = () => {
    const [row] = acp.listedRows([machine]);
    return hub.orderThreads([native, { ...row, acp: row }])[0].thread.id;
  };
  assert.equal(first(), "native");
  state.wakeups = { "gemini:chat": 1 };
  assert.equal(first(), "acp:gemini:chat");
  state.wakeups = {};
  assert.equal(first(), "native");

  native.thread.status = { running: true };
  const emit = (update) =>
    notify({
      method: "session/update",
      params: { agentId: "gemini", sessionId: "chat", update },
    });
  emit({
    sessionUpdate: "tool_call",
    toolCallId: "ask",
    status: "completed",
    title: "MCP Tool request_user_input_async",
    rawInput: {
      server: "mekugi-code-mode",
      tool: "request_user_input_async",
      args: { questions: [{ question: "Ship?" }] },
    },
    rawOutput: { ids: ["q1"] },
  });
  assert.equal(first(), "acp:gemini:chat");
  emit({
    sessionUpdate: "user_message_chunk",
    content: {
      type: "text",
      text: '<question_answers>[{"id":"q1","other":"yes"}]</question_answers>',
    },
  });
  assert.equal(first(), "native");

  emit({
    sessionUpdate: "tool_call",
    toolCallId: "cell",
    title: "MCP Tool wait",
    status: "completed",
    mekugiItems: [
      {
        type: "agentMessage",
        delivery: "async",
        id: "ask-2",
        questions: [{ id: "q5", question: "Deploy?", options: null }],
      },
    ],
  });
  assert.equal(first(), "acp:gemini:chat");
  assert.equal(acp.listedRows([machine])[0].thread.status.text, "Waiting for input");
  emit({
    sessionUpdate: "user_message_chunk",
    content: {
      type: "text",
      text: '<question_answers>[{"id":"q5","other":"no"}]</question_answers>',
    },
  });
  assert.equal(first(), "native");
});

test("a background Gemini reply stays above pins until reopened", async (t) => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "background");
  const state = new AcpMachineState(machine);
  acp.machines.set(machine.id, state);
  t.after(() => {
    state.close();
    acp.machines.delete(machine.id);
    hub.clearThreadFocus();
  });
  let notify;
  t.mock.method(AcpConnector.prototype, "onNotification", (handler) => {
    notify = handler;
    return () => {};
  });
  t.mock.method(AcpConnector.prototype, "connect", () => () => {});
  const prompt = Promise.withResolvers();
  let detached = false;
  t.mock.method(AcpConnector.prototype, "request", async (method, params, options) => {
    if (method === "session/prompt") {
      options.onSent();
      return prompt.promise;
    }
    if (method === "bridge/session/detach") detached = true;
    return { attached: true, items: [] };
  });
  state.start();
  state.connection = "open";
  state.agents = [{ id: "gemini", kind: "gemini", ready: true, label: "Gemini" }];
  const target = { agentId: "gemini", sessionId: "chat" };
  const pin = { owner: machine, thread: { id: "pin", status: {} } };
  await hub.togglePin(machine.id, "pin");
  const first = () => hub.orderThreads([pin, ...acp.listedRows([machine])])[0].thread.id;
  await state.attachSession("gemini", "chat");
  await state.sendPrompt("gemini", "chat", "Check the build");
  hub.clearThreadFocus();
  state.detachSession("gemini", "chat");
  await new Promise((resolve) => setTimeout(resolve, 40));
  assert.equal(detached, false);
  notify({
    method: "session/update",
    params: {
      ...target,
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "Done" } },
    },
  });
  const result = { stopReason: "end_turn" };
  notify({ method: "bridge/session/turn/ended", params: { ...target, result } });
  prompt.resolve(result);
  assert.equal(detached, true);
  const { thread: chat } = acp.listedRows([machine])[0];
  assert.equal(chat.status.running, false);
  assert.equal(hub.isUnread(machine.id, chat), true);
  assert.equal(first(), chat.id);
  await state.attachSession("gemini", "chat");
  assert.equal(hub.isUnread(machine.id, chat), true);
  acp.focusSession(machine.id, "gemini", "chat");
  assert.equal(hub.isUnread(machine.id, chat), false);
  assert.equal(first(), "pin");
});

for (const kind of ["agy", "gemini"]) {
  test(kind + " live and restored follow-ups carry their reply ID only", async (t) => {
    const machine = new Machine("Alpha", "https://alpha.example", "fixture", "reply-host");
    const state = new AcpMachineState(machine);
    acp.machines.set(machine.id, state);
    t.after(() => {
      state.close();
      acp.machines.delete(machine.id);
    });
    let notify;
    t.mock.method(AcpConnector.prototype, "onNotification", (handler) => {
      notify = handler;
      return () => {};
    });
    t.mock.method(AcpConnector.prototype, "connect", () => () => {});
    t.mock.method(AcpConnector.prototype, "fetchAgentUsage", async () => ({ agents: [] }));
    state.start();
    state.connection = "open";
    state.agents = [{ id: kind, kind, ready: true, label: kind }];
    const stream = new AcpStreamAdapter(machine, kind, "chat");
    const actions =
      kind === "agy"
        ? "<follow_up_actions><action>!inspect logs</action></follow_up_actions>"
        : '<ElicitationsGroup message="Next?"><Elicitation label="Logs" query="!inspect logs"/></ElicitationsGroup>';
    const sent = [];
    t.mock.method(AcpConnector.prototype, "request", async (method, params) => {
      if (method === "bridge/session/snapshot")
        return {
          attached: true,
          followUpSource: "restored",
          items: [
            { kind: "user", id: "request", text: "Check the build." },
            { kind: "assistant", id: "answer", text: "Failed.\n" + actions },
          ],
        };
      if (method === "session/prompt") sent.push(params);
      return { stopReason: "end_turn" };
    });
    const session = await state.attachSession(kind, "chat");
    assert.equal(stream.followUp.text, "Failed.");
    session.stopReason = "cancelled";
    assert.equal(stream.followUp, undefined);
    session.stopReason = "end_turn";
    session.activeTurn = true;
    assert.equal(stream.followUp, undefined);
    session.activeTurn = false;
    const query = stream.followUp.followUps.actions[0].query;
    session.followUpSource = undefined;
    assert.equal(stream.followUp, undefined);
    await assert.rejects(stream.sendFollowUp(query), /no longer available/);
    session.followUpSource = "restored";
    await stream.sendFollowUp(query);
    assert.equal(stream.followUp, undefined);
    assert.equal(stream.transcriptEntries.at(-2).followUps.actions.length, 1);

    const target = { agentId: kind, sessionId: "chat" };
    notify({
      method: "session/update",
      params: {
        ...target,
        update: {
          sessionUpdate: "agent_message_chunk",
          content: { type: "text", text: "Failed again.\n" + actions },
        },
      },
    });
    notify({
      method: "bridge/session/turn/ended",
      params: { ...target, result: { stopReason: "end_turn" }, followUpSource: "live" },
    });
    assert.equal(stream.followUp.text, "Failed again.");
    await stream.sendFollowUp(query);
    await stream.send(query);
    const plain = { ...target, prompt: [{ type: "text", text: "!inspect logs" }] };
    assert.deepEqual(sent, [
      { ...plain, followUpSource: "restored" },
      { ...plain, followUpSource: "live" },
      plain,
    ]);

    // A Stop hook block after the reply renders as a hook entry and keeps the offer active.
    notify({
      method: "session/update",
      params: {
        ...target,
        update: {
          sessionUpdate: "agent_message_chunk",
          messageId: "step-72",
          content: { type: "text", text: "Ready to ship.\n" + actions },
        },
      },
    });
    notify({
      method: "session/update",
      params: {
        ...target,
        update: {
          sessionUpdate: "hook",
          itemId: "hook-step-73",
          hook: { event: "stop", status: "blocked", text: "Notice: 'main' updated." },
        },
      },
    });
    notify({
      method: "session/update",
      params: {
        ...target,
        update: {
          sessionUpdate: "agent_message_chunk",
          messageId: "step-74",
          content: { type: "text", text: "Checked main; no conflicts." },
        },
      },
    });
    notify({
      method: "bridge/session/turn/ended",
      params: { ...target, result: { stopReason: "end_turn" }, followUpSource: "post-hook" },
    });
    assert.equal(stream.transcriptEntries.at(-2).kind, "hook");
    assert.equal(stream.followUp.text, "Ready to ship.");
    await stream.sendFollowUp(query);
    assert.deepEqual(sent.at(-1), { ...plain, followUpSource: "post-hook" });
  });
}

test("AGY uses a saved WebUI name and forks the original session in its workspace", async (t) => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "agy-host");
  const state = new AcpMachineState(machine);
  acp.machines.set(machine.id, state);
  t.after(() => {
    state.close();
    acp.machines.delete(machine.id);
  });
  state.connection = "open";
  state.agents = [
    {
      id: "custom-agy",
      kind: "agy",
      ready: true,
      label: "Antigravity",
      agentCapabilities: { sessionCapabilities: { fork: {}, close: {} } },
    },
  ];
  const stream = new AcpStreamAdapter(machine, "custom-agy", "source");
  let branch = "source";
  t.mock.method(AcpConnector.prototype, "request", async (method, params) => {
    if (method === "session/list")
      return { sessions: [{ sessionId: "source", title: "Original", cwd: "/work" }] };
    if (method === "bridge/session/snapshot")
      return { attached: true, items: [], title: "Original" };
    if (method === "session/close") return {};
    assert.equal(method, "session/fork");
    assert.deepEqual(params, {
      agentId: "custom-agy",
      sessionId: "source",
      cwd: "/work",
      mcpServers: [],
    });
    return { sessionId: branch };
  });
  await state.refreshSessions(true);
  await state.attachSession("custom-agy", "source");
  assert.equal(await stream.rename("My review"), undefined);
  await state.refreshSessions(true);
  assert.equal(acp.listedRows([machine])[0].thread.title, "My review");
  blockedWrite = true;
  assert.ok(await stream.rename("Not saved"));
  blockedWrite = false;
  assert.equal(stream.session.title, "My review");
  assert.ok((await stream.fork()).error);
  assert.equal(state.rows.length, 1);
  branch = "child";
  assert.deepEqual(await stream.fork(), { id: "child" });
  assert.equal(state.rows.find((row) => row.sessionId === "child").thread.workspace, "/work");
  assert.equal(await state.closeSession("custom-agy", "source"), undefined);
  assert.equal((await restore()).threadState(machine.id, stream.stateId)?.alias, "My review");
});

function acpTitleFixture(t, kind = "gemini") {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "title-host");
  const state = new AcpMachineState(machine);
  acp.machines.set(machine.id, state);
  t.after(() => {
    state.close();
    acp.machines.delete(machine.id);
  });
  let notify;
  t.mock.method(AcpConnector.prototype, "onNotification", (fn) => {
    notify = fn;
    return () => {};
  });
  t.mock.method(AcpConnector.prototype, "connect", () => () => {});
  t.mock.method(AcpConnector.prototype, "fetchAgentUsage", async () => ({ agents: [] }));
  state.start();
  state.connection = "open";
  state.agents = [
    {
      id: kind,
      label: kind,
      kind,
      ready: true,
      agentCapabilities:
        kind === "gemini" ? { sessionCapabilities: { setTitle: {}, fork: {} } } : {},
    },
  ];
  const stream = new AcpStreamAdapter(machine, kind, "chat");
  return { machine, state, stream, notify };
}

test("a slow agent cannot block Gemini listings or restore an older result", async (t) => {
  const { state } = acpTitleFixture(t);
  state.agents.push({ id: "slow", kind: "agy", ready: true });
  const slow = Promise.withResolvers();
  const older = Promise.withResolvers();
  let polls = 0;
  t.mock.method(AcpConnector.prototype, "request", async (method, { agentId }) => {
    assert.equal(method, "session/list");
    if (agentId === "slow") return slow.promise;
    if (++polls === 2) return older.promise;
    return { sessions: [{ sessionId: "chat", _meta: { running: polls === 1 } }] };
  });
  const first = state.refreshSessions(true);
  await new Promise(setImmediate);
  assert.equal(state.rows[0]?.thread.status.running, true);
  const second = state.refreshSessions(true);
  const third = state.refreshSessions(true);
  await new Promise(setImmediate);
  assert.equal(state.rows[0].thread.status.running, false);
  older.resolve({ sessions: [{ sessionId: "chat", _meta: { running: true } }] });
  slow.reject(new Error("timeout"));
  await Promise.all([first, second, third]);
  assert.equal(state.rows[0].thread.status.running, false);
});

test("a prompt rejected before socket dispatch leaves the composer send failed", async (t) => {
  const { state, stream } = acpTitleFixture(t);
  t.mock.method(AcpConnector.prototype, "request", async () => {
    throw new TransportError("not connected", "network");
  });
  await assert.rejects(
    stream.send("Check", [], [{ name: "note", text: "details" }]),
    /not connected/,
  );
  const session = state.getOrCreateSession("gemini", "chat");
  assert.equal(session.latestDelivery.state, "failed");
  assert.equal(session.activeTurn, false);
  assert.equal(state.rows[0].thread.status.running, false);
});

test("Gemini listing activity survives idle snapshots and runtime, then refreshes the reply", async (t) => {
  const { state, stream, notify } = acpTitleFixture(t);
  let running = true;
  let snapshots = 0;
  t.mock.method(AcpConnector.prototype, "request", async (method) => {
    if (method === "session/list") return { sessions: [{ sessionId: "chat", _meta: { running } }] };
    if (method !== "bridge/session/snapshot") throw new Error(method);
    snapshots++;
    return {
      attached: true,
      activeTurn: false,
      working: false,
      items: [{ kind: "assistant", id: "reply", text: running ? "Partial" : "Finished" }],
    };
  });
  const runtime = (working, subagents = []) =>
    notify({
      method: "bridge/session/runtime",
      params: { agentId: "gemini", sessionId: "chat", working, subagents },
    });
  const check = (expected) => {
    assert.equal(state.rows[0].thread.status.running, expected);
    assert.equal(stream.status.running, expected);
  };
  await state.refreshSessions(true);
  const session = await state.attachSession("gemini", "chat");
  runtime(false);
  check(true);
  running = false;
  await state.refreshSessions(true);
  await new Promise(setImmediate);
  check(false);
  assert.equal(snapshots, 2);
  assert.equal(session.projection.items.at(-1).text, "Finished");
  runtime(true);
  await state.refreshSessions(true);
  check(true);
  runtime(false, [{ state: "working", sessionId: "child", label: "Helper" }]);
  await state.refreshSessions(true);
  check(true);
  runtime(false);
  check(false);
});

test("Gemini raw links and retained rows converge on the mapped draft", async (t) => {
  const { state } = acpTitleFixture(t);
  const draft = "gemini-draft:known";
  t.mock.method(AcpConnector.prototype, "request", async (method) => {
    if (method === "session/list") {
      return { sessions: [{ sessionId: draft, _meta: { remoteCid: "c_known" } }] };
    }
    return { attached: true, sessionId: draft, items: [] };
  });
  const session = await state.attachSession("gemini", "c_known");
  assert.equal(session.sessionId, draft);
  assert.deepEqual(
    state.rows.map((r) => r.sessionId),
    [draft],
  );
  state.getOrCreateSession("gemini", "c_known").draftText = "unsent";
  await state.refreshSessions(true);
  assert.equal(session.draftText, "unsent");
  assert.deepEqual(
    state.rows.map((r) => r.sessionId),
    [draft],
  );
  assert.equal(state.sessions.size, 1);
});

test("Gemini listing titles survive snapshots and streaming in the sidebar and breadcrumb", async (t) => {
  const { machine, state, stream, notify } = acpTitleFixture(t);
  const target = { agentId: "gemini", sessionId: "chat" };
  const prompt = "Check the build";
  let title;
  t.mock.method(AcpConnector.prototype, "request", async (method) => {
    if (method === "session/list") return { sessions: [{ sessionId: "chat", title }] };
    if (method === "bridge/session/snapshot") return { attached: true, items: [], title: prompt };
    throw new Error(method);
  });
  function checkTitles(expected) {
    assert.equal(acp.listedRows([machine])[0].thread.title, expected);
    assert.equal(stream.session.title, expected);
  }

  await state.attachSession("gemini", "chat");
  checkTitles(prompt);
  title = "Build review";
  await state.refreshSessions(true);
  checkTitles(title);
  notify({
    method: "session/update",
    params: {
      ...target,
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "Done" } },
    },
  });
  checkTitles(title);
  await state.attachSession("gemini", "chat");
  checkTitles(title);
  title = "Updated review";
  await state.refreshSessions(true);
  checkTitles(title);
});

test("MCP renames update both list-only and attached sessions", async (t) => {
  const { machine, state, stream, notify } = acpTitleFixture(t, "agy");
  t.mock.method(AcpConnector.prototype, "request", async (method) =>
    method === "session/list"
      ? { sessions: [{ sessionId: "chat", title: "Original" }] }
      : { attached: true, items: [] },
  );
  await state.refreshSessions(true);
  const rename = (title) =>
    notify({
      method: "bridge/session/title/changed",
      params: { agentId: "agy", sessionId: "chat", title },
    });
  rename("Restore drafts");
  assert.equal(acp.listedRows([machine])[0].thread.title, "Restore drafts");
  await state.attachSession("agy", "chat");
  rename("Verify recovery");
  assert.equal(stream.session.title, "Verify recovery");
  assert.equal(acp.listedRows([machine])[0].thread.title, "Verify recovery");
});

test("Gemini renames reach the adapter and only archive state is saved locally", async (t) => {
  const { machine, state, stream, notify } = acpTitleFixture(t);
  assert.equal(stream.canRename, true);
  assert.equal(stream.canFork, false);
  assert.ok((await stream.fork()).error);
  let title = "Original";
  t.mock.method(AcpConnector.prototype, "request", async (method, params) => {
    if (method === "session/list") return { sessions: [{ sessionId: "chat", title }] };
    if (method === "bridge/session/snapshot") return { attached: true, items: [], title };
    if (method !== "session/set_title" || params.title === "Rejected")
      throw new TransportError("Gemini refused the rename", "refused");
    if (params.title === "From list") return { title: "Confirmed list title" };
    assert.deepEqual(params, { agentId: "gemini", sessionId: "chat", title: "New name" });
    title = params.title;
    notify({
      method: "session/update",
      params: {
        agentId: "gemini",
        sessionId: "chat",
        update: { sessionUpdate: "session_info_update", title },
      },
    });
    return { title };
  });
  await state.refreshSessions(true);
  const id = state.rows[0].stateId;
  const rows = () => acp.listedRows([machine]);
  assert.equal(await listedActions(rows()[0]).rename("From list"), undefined);
  assert.equal(rows()[0].thread.title, "Confirmed list title");
  await state.attachSession("gemini", "chat");
  assert.equal(stream.session.title, "Confirmed list title");
  assert.equal(await stream.rename("New name"), undefined);
  assert.equal(stream.session.title, "New name");
  assert.equal(rows()[0].thread.title, "New name");
  await state.refreshSessions(true);
  assert.equal(rows()[0].thread.title, "New name");
  assert.equal(hub.threadState(machine.id, id)?.title, undefined);
  blockedWrite = true;
  assert.match(await stream.rename("Rejected"), /Gemini refused/);
  assert.ok(await hub.archiveAcpThread(machine.id, id));
  assert.equal(rows()[0].thread.title, "New name");
  blockedWrite = false;
  await hub.archiveAcpThread(machine.id, id);
  assert.deepEqual(rows(), []);
  const restored = await restore();
  assert.equal(restored.isArchived(machine.id, id), true);
});

test("Gemini opt-out requires acknowledgement before sending a prompt", async (t) => {
  const state = new AcpMachineState(new Machine("Alpha", "https://alpha.example", "fixture", "m1"));
  const requests = [];
  t.mock.method(AcpConnector.prototype, "request", async (method, params) => {
    requests.push({ method, params });
    return { sessionId: "legacy" };
  });
  const result = await state.createAndSend("gemini", "/repo", "hello", [], {
    geminiContext: false,
  });
  assert.match(result.error, /Update the Gemini connector/);
  assert.deepEqual(requests, [
    {
      method: "session/new",
      params: { agentId: "gemini", cwd: "/repo", mcpServers: [], geminiContext: false },
    },
  ]);
});

test("AcpMachineState queues, takes, steers, and handles server-drained turn lifecycle", async (t) => {
  const machine = new Machine("Alpha", "https://alpha.example", "fixture", "m1");
  let onState;
  let onOpen;
  let onNotification;
  t.mock.method(AcpConnector.prototype, "connect", (state, open) => {
    onState = state;
    onOpen = open;
    return () => {};
  });
  t.mock.method(AcpConnector.prototype, "onNotification", (listener) => {
    onNotification = listener;
    return () => {};
  });
  const requests = [];
  t.mock.method(AcpConnector.prototype, "request", async (method, params) => {
    requests.push({ method, params });
    if (method === "session/list") return { sessions: [] };
    if (method === "bridge/session/queue/add") {
      return {
        item: {
          id: "q-1",
          text: params.text,
          prompt: params.prompt,
          createdAt: 1000,
        },
        queued: [
          {
            id: "q-1",
            text: params.text,
            prompt: params.prompt,
            createdAt: 1000,
          },
        ],
      };
    }
    if (method === "bridge/session/queue/take") {
      return {
        item: {
          id: "q-1",
          text: "follow up",
          images: [{ data: "AA==", mimeType: "image/png" }],
          prompt: [{ type: "text", text: "follow up" }],
          createdAt: 1000,
        },
        queued: [],
      };
    }
    if (method === "bridge/session/queue/steer") {
      return { steered: true, queued: [] };
    }
    return {};
  });
  t.mock.method(AcpConnector.prototype, "fetchAgentUsage", async () => ({ agents: [] }));

  const acpState = new AcpMachineState(machine);
  try {
    acpState.start();
    onState("open");
    onOpen({ agents: [{ id: "agy", label: "Antigravity", kind: "agy", ready: true }] });
    await new Promise((r) => setTimeout(r, 15));

    await acpState.queuePrompt("agy", "sess-1", "follow up");
    const session = acpState.getOrCreateSession("agy", "sess-1");
    assert.equal(session.queued.length, 1);
    assert.equal(session.queued[0]?.text, "follow up");

    const taken = await acpState.takeQueuedPrompt("agy", "sess-1", "q-1");
    assert.equal(taken?.text, "follow up");
    assert.equal(taken?.images?.length, 1);
    assert.equal(session.queued.length, 0);

    onNotification({
      method: "bridge/session/queue/changed",
      params: {
        agentId: "agy",
        sessionId: "sess-1",
        queued: [
          {
            id: "q-2",
            text: "second",
            prompt: [{ type: "text", text: "second" }],
            createdAt: 2000,
          },
        ],
      },
    });
    assert.equal(session.queued.length, 1);

    await acpState.steerQueuedPrompt("agy", "sess-1", "q-2");
    assert.equal(session.queued.length, 0);
    assert.ok(
      requests.some((r) => r.method === "bridge/session/queue/steer" && r.params.id === "q-2"),
    );

    onNotification({
      method: "bridge/session/prompt/started",
      params: { agentId: "agy", sessionId: "sess-1", text: "second" },
    });
    await new Promise((r) => setTimeout(r, 15));
    assert.equal(session.activeTurn, true);
    assert.ok(session.projection.items.some((it) => it.kind === "user" && it.text === "second"));

    onNotification({
      method: "bridge/session/turn/ended",
      params: { agentId: "agy", sessionId: "sess-1", result: { stopReason: "end_turn" } },
    });
    assert.equal(session.activeTurn, false);
    assert.equal(session.stopReason, "end_turn");
  } finally {
    acpState.close();
    machine.close();
  }
});

test("archiving or deleting the active thread keeps the sidebar thread view open instead of opening the threads page", async (t) => {
  t.mock.method(AcpConnector.prototype, "fetchAgentUsage", async () => ({ agents: [] }));

  t.mock.method(Connector.prototype, "request", async () => ({}));
  t.mock.method(AcpConnector.prototype, "request", async () => ({}));

  const m1 = new Machine("m1", "https://m1.invalid", "tok1", "m1");
  const m2 = new Machine("m2", "https://m2.invalid", "tok2", "m2");
  m1.connection = "open";
  m2.connection = "open";
  m1.sessions = [
    { id: "t1", title: "Active thread", status: {}, updated: 200 },
    { id: "t2", title: "Other thread", status: {}, updated: 100 },
  ];
  m2.sessions = [{ id: "t3", title: "Remote thread", status: {}, updated: 150 }];

  const prevMachines = hub.machines;
  hub.machines = [m1, m2];
  const acpState = new AcpMachineState(m1);
  acpState.rows = [
    {
      key: "m1:agy:s1",
      stateId: "acp:agy:s1",
      owner: m1,
      agentId: "agy",
      agentKind: "agy",
      agentLabel: "Antigravity",
      sessionId: "s1",
      thread: { id: "s1", title: "ACP thread", status: {}, updated: 300 },
    },
  ];

  try {
    // Archiving a non-active thread leaves the active thread open.
    select("m1");
    select("m1", "t1");
    assert.equal(await hub.archiveThread(m1, "t2"), undefined);
    assert.equal(view.machine, "m1");
    assert.equal(view.session, "t1");
    assert.equal(view.newThread, false);

    // Archiving the active thread preserves its transcript and removes its listing.
    assert.equal(await hub.archiveThread(m1, "t1"), undefined);
    assert.equal(view.machine, "m1");
    assert.equal(view.session, "t1");
    assert.equal(view.newThread, false);
    assert.equal(view.allMachines, undefined);
    assert.deepEqual(m1.sessions, []);

    // Deleting the active thread in All-machines mode preserves allMachines scope and stays in thread sidebar view.
    m1.sessions = [{ id: "t4", title: "Fleet thread", status: {}, updated: 400 }];
    select(undefined);
    select("m1", "t4");
    assert.equal(hub.allMachines, true);
    assert.equal(await hub.deleteThread(m1, "t4"), undefined);
    assert.equal(view.machine, "m1");
    assert.equal(view.session, undefined);
    assert.equal(view.newThread, true);
    assert.equal(view.allMachines, true);
    assert.equal(hub.allMachines, true);

    // Closing the active ACP session also stays in compose view with allMachines preserved.
    selectAcp("m1", "agy", "s1");
    assert.equal(view.acpAgent, "agy");
    assert.equal(view.acpSession, "s1");
    await hub.archiveAcpThread("m1", "acp:agy:s1");
    assert.equal(view.acpSession, "s1");
    assert.equal(view.acpAgent, "agy");
    assert.equal(hub.allMachines, true);
    assert.equal(await acpState.closeSession("agy", "s1"), undefined);
    assert.equal(view.machine, "m1");
    assert.equal(view.acpAgent, undefined);
    assert.equal(view.acpSession, undefined);
    assert.equal(view.newThread, true);
    assert.equal(view.allMachines, true);
  } finally {
    acpState.close();
    m1.close();
    m2.close();
    hub.machines = prevMachines;
    select(undefined);
  }
});

test("ACP prompt disconnect preserves live work and reattaches without resending or leaking refs", async (t) => {
  const state = new AcpMachineState(
    new Machine("Alpha", "https://alpha.example", "fixture", "resume"),
  );
  t.after(() => state.close());
  let connect, open, notify;
  t.mock.method(AcpConnector.prototype, "connect", (onState, onOpen) => {
    connect = onState;
    open = onOpen;
    return () => {};
  });
  t.mock.method(AcpConnector.prototype, "onNotification", (listener) => {
    notify = listener;
    return () => {};
  });
  const prompt = Promise.withResolvers();
  const calls = [];
  const detached = Promise.withResolvers();
  let activeTurn = false;
  t.mock.method(AcpConnector.prototype, "request", async (method, params, options) => {
    calls.push(method);
    if (method === "bridge/session/detach") detached.resolve();
    if (method === "session/prompt") {
      options.onSent();
      return prompt.promise;
    }
    if (method === "bridge/session/snapshot") return { activeTurn, attached: true, items: [] };
    return {};
  });
  const reconnect = () => {
    connect("open");
    open({ agents: [{ id: "gemini", kind: "gemini", ready: true }] });
  };
  const target = { agentId: "gemini", sessionId: "chat" };
  state.start();
  reconnect();
  const session = await state.attachSession("gemini", "chat");
  await state.sendPrompt("gemini", "chat", "Check");
  notify({
    method: "session/update",
    params: {
      ...target,
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "Starting" } },
    },
  });
  connect("lost");
  prompt.reject(new TransportError("disconnected", "network"));
  await new Promise(setImmediate);
  assert.equal(session.activeTurn, true);
  assert.equal(session.projection.items.at(-1).streaming, true);
  assert.equal(session.error, undefined);
  assert.equal(state.rows[0].thread.status.running, true);
  for (const working of [true, false]) {
    activeTurn = working;
    reconnect();
    await new Promise(setImmediate);
    assert.equal(session.activeTurn, working);
    assert.equal(state.rows[0].thread.status.running, working);
    if (working) connect("lost");
  }
  state.detachSession("gemini", "chat");
  const timeout = setTimeout(() => detached.reject(new Error("no detach")), 2000);
  await detached.promise.finally(() => clearTimeout(timeout));
  assert.equal(calls.filter((m) => m === "session/prompt").length, 1);
  assert.equal(calls.filter((m) => m === "bridge/session/snapshot").length, 3);
  assert.equal(calls.filter((m) => m === "bridge/session/detach").length, 1);
});

test("ACP attach clears stale activeTurnId on idle snapshot and honors turn/ended after reattach", async (t) => {
  t.mock.method(AcpConnector.prototype, "fetchAgentUsage", async () => ({ agents: [] }));
  t.mock.method(Connector.prototype, "request", async () => ({}));

  let onState;
  let onOpen;
  let onNotification;
  t.mock.method(AcpConnector.prototype, "connect", (state, open) => {
    onState = state;
    onOpen = open;
    return () => {};
  });
  t.mock.method(AcpConnector.prototype, "onNotification", (listener) => {
    onNotification = listener;
    return () => {};
  });

  let snapResponse = {
    agentId: "agy",
    sessionId: "sess-reattach",
    attached: true,
    activeTurn: true,
    turnStartedAt: 1700000000000,
    totalItems: 1,
    startIndex: 0,
    hasEarlier: false,
    items: [{ kind: "user", id: "u-0", text: "hi" }],
    pendingPermissions: [],
  };
  t.mock.method(AcpConnector.prototype, "request", async (method) => {
    if (method === "bridge/session/snapshot") return snapResponse;
    return {};
  });

  const machine = new Machine("host", "https://example.test", "tok", "m-stale");
  const acpState = new AcpMachineState(machine);
  try {
    acpState.start();
    onState("open");
    onOpen({ agents: [{ id: "agy", label: "Antigravity", kind: "agy", ready: true }] });
    const session = await acpState.attachSession("agy", "sess-reattach");
    assert.equal(session.activeTurn, true);
    assert.equal(session.turnStartedAt, 1700000000000);

    // Live agent_message_chunk marks the trailing assistant message streaming,
    // then bridge/session/turn/ended must finalize streaming and clear activeTurn.
    onNotification({
      method: "session/update",
      params: {
        agentId: "agy",
        sessionId: "sess-reattach",
        update: {
          sessionUpdate: "agent_message_chunk",
          content: { type: "text", text: "Done." },
        },
      },
    });
    onNotification({
      method: "bridge/session/turn/ended",
      params: {
        agentId: "agy",
        sessionId: "sess-reattach",
        result: { stopReason: "end_turn" },
      },
    });
    await new Promise((r) => setTimeout(r, 15));

    assert.equal(session.activeTurn, false);
    assert.equal(session.activeTurnId, undefined);
    assert.equal(session.turnStartedAt, undefined);
    const lastItem = session.projection.items.at(-1);
    assert.equal(lastItem?.kind, "assistant");
    assert.equal(lastItem?.streaming, false);

    // If a client had a stale activeTurnId and re-attaches to an idle snapshot,
    // attachSession must clear activeTurnId and turnStartedAt.
    session.activeTurnId = "stale-turn";
    session.turnStartedAt = 1700000001000;
    snapResponse = {
      ...snapResponse,
      activeTurn: false,
      turnStartedAt: undefined,
    };
    await acpState.attachSession("agy", "sess-reattach");
    assert.equal(session.activeTurn, false);
    assert.equal(session.activeTurnId, undefined);
    assert.equal(session.turnStartedAt, undefined);
  } finally {
    acpState.close();
    machine.close();
  }
});
