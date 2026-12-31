import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

const { Connector, TransportError, endpointURL, parseSelection, selectionHash, unknownOutcome } =
  await import("./transport.ts");
const { protocolVersion, subprotocol } = await import("./protocol.ts");

const initResponse = {
  userAgent: "mekugi-app-server/0.1",
  codexHome: "/home/test/.codex",
  platformFamily: "unix",
  platformOs: "linux",
};

function deferred() {
  let resolve, reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

class FakeSocket extends EventTarget {
  static CONNECTING = 0;
  static OPEN = 1;
  static CLOSING = 2;
  static CLOSED = 3;
  static instances = [];
  static onSend = null;
  static autoOpen = true;
  static negotiatedProtocol = subprotocol;

  readyState = FakeSocket.CONNECTING;
  bufferedAmount = 0;
  sent = [];

  constructor(url, protocol) {
    super();
    this.url = String(url);
    this.requestedProtocol = protocol;
    this.protocol = FakeSocket.negotiatedProtocol;
    FakeSocket.instances.push(this);
    if (FakeSocket.autoOpen) {
      queueMicrotask(() => this.open());
    }
  }

  open() {
    if (this.readyState !== FakeSocket.CONNECTING) return;
    this.readyState = FakeSocket.OPEN;
    this.dispatchEvent(new Event("open"));
  }

  send(raw) {
    const parsed = JSON.parse(raw);
    this.sent.push(parsed);
    FakeSocket.onSend?.(this, parsed);
  }

  receive(payload) {
    this.dispatchEvent(new MessageEvent("message", { data: JSON.stringify(payload) }));
  }

  reply(request, result, includeJsonrpc = false) {
    const frame = includeJsonrpc
      ? { jsonrpc: "2.0", id: request.id, result }
      : { id: request.id, result };
    this.receive(frame);
  }

  replyError(request, error) {
    this.receive({ jsonrpc: "2.0", id: request.id, error });
  }

  close(code) {
    if (this.readyState === FakeSocket.CLOSED) return;
    this.readyState = FakeSocket.CLOSED;
    this.dispatchEvent(Object.assign(new Event("close"), { code }));
  }
}

const flush = () => new Promise((resolve) => setImmediate(resolve));

const originalSecure = globalThis.isSecureContext;
const originalWebSocket = globalThis.WebSocket;
const originalFetch = globalThis.fetch;

afterEach(() => {
  FakeSocket.instances = [];
  FakeSocket.onSend = null;
  FakeSocket.autoOpen = true;
  FakeSocket.negotiatedProtocol = subprotocol;
  globalThis.isSecureContext = originalSecure;
  globalThis.WebSocket = originalWebSocket;
  globalThis.fetch = originalFetch;
});

test("endpointURL normalizes valid HTTP/HTTPS URLs and rejects invalid ones", () => {
  assert.equal(endpointURL("https://box.example/"), "https://box.example");
  assert.equal(endpointURL("http://127.0.0.1:7778///"), "http://127.0.0.1:7778");
  assert.throws(() => endpointURL("ws://box.example"));
  assert.throws(() => endpointURL("https://user:pass@box.example"));
  assert.throws(() => endpointURL("https://box.example/?token=abc"));
});

test("selectionHash and parseSelection round-trip machine, thread, and agent", () => {
  const combined = parseSelection(
    selectionHash({ machine: "m1", session: "t1", allMachines: true }),
  );
  assert.equal(combined.allMachines, true);
  assert.equal(combined.machine, "m1");
  const hash = selectionHash({ machine: "m1", session: "t1", agent: "/root/helper" });
  assert.deepEqual(parseSelection(hash), {
    machine: "m1",
    newThread: false,
    session: "t1",
    agent: "/root/helper",
  });
  assert.deepEqual(
    parseSelection(selectionHash({ machine: "m1", session: "t1", agent: "/root" })),
    {
      machine: "m1",
      newThread: false,
      session: "t1",
      agent: undefined,
    },
  );
});

test("workbench and composition routes never infer a target", () => {
  const machine = "a&b";
  assert.equal(parseSelection(selectionHash({ machine })).newThread, false);
  assert.deepEqual(parseSelection(selectionHash({ machine, newThread: true })), {
    machine,
    newThread: true,
    session: undefined,
    agent: undefined,
  });
  assert.equal(parseSelection("#machine=a&thread=b&new=1").newThread, false);
  assert.equal(parseSelection("#new=1").newThread, false);
  assert.equal(parseSelection("#thread=b").session, undefined);
});

test("parseSelection extracts message prefill on scoped routes and selectionHash omits it", () => {
  const threadSel = parseSelection(
    "#machine=arch-dev&thread=t1&message=Continue+work%0Awith+context",
  );
  assert.equal(threadSel.machine, "arch-dev");
  assert.equal(threadSel.session, "t1");
  assert.equal(threadSel.message, "Continue work\nwith context");
  assert.equal(selectionHash(threadSel), "#machine=arch-dev&thread=t1");

  const newSel = parseSelection(
    "#machine=arch-dev&new=1&from=t0&model=gpt-5&effort=high&profile=work&cwd=%2Fsrv%2Fapp&message=Check+failed+backup",
  );
  assert.equal(newSel.newThread, true);
  assert.equal(newSel.fromThread, "t0");
  assert.equal(newSel.model, "gpt-5");
  assert.equal(newSel.effort, "high");
  assert.equal(newSel.profile, "work");
  assert.equal(newSel.cwd, "/srv/app");
  assert.equal(newSel.message, "Check failed backup");
  assert.equal(selectionHash(newSel), "#machine=arch-dev&new=1");

  const acpSel = parseSelection("#machine=arch-dev&acp=claude&session=s1&message=Continue+ACP");
  assert.equal(acpSel.acpAgent, "claude");
  assert.equal(acpSel.acpSession, "s1");
  assert.equal(acpSel.message, "Continue ACP");
  assert.equal(selectionHash(acpSel), "#machine=arch-dev&acp=claude&session=s1");

  assert.equal(parseSelection("#message=orphan").message, undefined);
  assert.equal(parseSelection("#machine=pve&message=unscoped").message, undefined);
});

test("native handshake sends initialize with token + capabilities and follows with initialized notification", async () => {
  globalThis.WebSocket = FakeSocket;
  const connector = new Connector("https://box.example", "secret-token");
  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") {
      assert.equal(message.jsonrpc, "2.0");
      assert.equal(message.params.token, "secret-token");
      assert.equal(message.params.clientInfo.name, "mekugi-webui");
      assert.equal(message.params.capabilities.experimentalApi, true);
      assert.equal(message.params.capabilities.requiredHumanApproval, true);
      // Native app-server omits "jsonrpc" on responses
      socket.reply(message, initResponse, false);
    } else if (message.method === "thread/list") {
      socket.reply(message, { data: [], nextCursor: null, backwardsCursor: null }, false);
    }
  };

  const result = await connector.request("thread/list", { limit: 10 });
  assert.deepEqual(result.data, []);
  const socket = FakeSocket.instances[0];
  assert.equal(socket.requestedProtocol, subprotocol);
  assert.equal(socket.url, "wss://box.example/api/control");
  assert.deepEqual(
    socket.sent.map((m) => m.method),
    ["initialize", "initialized", "thread/list"],
  );
  assert.equal(socket.sent[1].id, undefined);
  connector.close();
});

test("server notifications and server requests dispatch and respond over the native channel", async () => {
  globalThis.WebSocket = FakeSocket;
  const connector = new Connector("https://box.example", "token-1");
  const notifications = [];
  const serverRequests = [];
  connector.onNotification((n) => notifications.push(n));
  connector.onServerRequest((r) => serverRequests.push(r));

  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") {
      socket.reply(message, initResponse);
    } else if (message.method === "thread/list") {
      socket.reply(message, { data: [], nextCursor: null, backwardsCursor: null });
    }
  };

  await connector.request("thread/list", {});
  const socket = FakeSocket.instances[0];

  // Native notification without jsonrpc field
  socket.receive({
    method: "thread/name/updated",
    params: { threadId: "t1", threadName: "Renamed" },
  });
  assert.equal(notifications.length, 1);
  assert.equal(notifications[0].method, "thread/name/updated");

  // Native server request (approval)
  socket.receive({
    id: 42,
    method: "item/commandExecution/requestApproval",
    params: {
      kind: "command",
      threadId: "t1",
      turnId: "turn1",
      itemId: "item1",
      startedAtMs: 1000,
      environmentId: null,
      command: "ls -la",
    },
  });
  assert.equal(serverRequests.length, 1);
  assert.equal(serverRequests[0].id, 42);

  connector.respond(42, { decision: "accept" });
  assert.deepEqual(socket.sent.at(-1), {
    jsonrpc: "2.0",
    id: 42,
    result: { decision: "accept" },
  });
  connector.close();
});

test("a returning prompt listener sees only requests still pending on the connection", async () => {
  globalThis.WebSocket = FakeSocket;
  const connector = new Connector("https://box.example", "token-1");
  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") socket.reply(message, initResponse);
    if (message.method === "thread/list") socket.reply(message, { data: [] });
  };
  await connector.request("thread/list", {});
  const socket = FakeSocket.instances[0];
  const approval = {
    id: 42,
    method: "item/commandExecution/requestApproval",
    params: {
      kind: "command",
      threadId: "a",
      turnId: "turn1",
      itemId: "item1",
      startedAtMs: 1000,
      environmentId: null,
      command: "pwd",
    },
  };
  const received = [];
  const leave = connector.onServerRequest((request) => received.push(request));
  socket.receive(approval);
  socket.receive(approval);
  assert.equal(received.length, 1);
  leave();

  const resolve = (threadId, requestId) =>
    socket.receive({ method: "serverRequest/resolved", params: { threadId, requestId } });
  const question = {
    id: "42",
    method: "item/tool/requestUserInput",
    params: {
      threadId: "a",
      turnId: "turn1",
      itemId: "item2",
      isBlocking: true,
      autoResolutionMs: null,
      questions: [{ id: "q1", question: "Which option?", options: null }],
    },
  };
  socket.receive(question);
  const mcp = {
    id: 44,
    method: "mcpServer/elicitation/request",
    params: {
      threadId: "a",
      mode: "form",
      _meta: { codex_approval_kind: "mcp_tool_call", tool_name: "update" },
    },
  };
  socket.receive(mcp);
  socket.receive(mcp);
  const guard = {
    id: 43,
    method: "shellGuard/requestSecret",
    params: { threadId: "a", turnId: "turn1", startedAtMs: 1000, kind: "sudoPassword" },
  };
  socket.receive(guard);
  socket.receive(guard);
  resolve("b", 42);
  const replayed = [];
  connector.onServerRequest((request) => replayed.push(request))();
  assert.equal(replayed[0], received[0], "Replayed requests retain their draft identity");
  assert.deepEqual(replayed, [approval, question, mcp, guard]);
  globalThis.isSecureContext = true;
  const current = replayed.at(-1);
  assert.equal(connector.respondSecret(guard, "stale"), false);
  assert.equal(connector.respondSecret(current, " 1 fixture "), true);
  assert.equal(connector.respondSecret(current, "duplicate"), false);
  assert.deepEqual(
    socket.sent.filter((frame) => frame.id === 43),
    [
      {
        jsonrpc: "2.0",
        id: 43,
        result: { decision: "provide", secret: " 1 fixture ", reason: null },
      },
    ],
  );
  resolve("a", mcp.id);

  resolve("a", 42);
  replayed.length = 0;
  connector.onServerRequest((request) => replayed.push(request))();
  assert.deepEqual(replayed, [question], "A numeric resolution does not remove a string ID");

  connector.respond("42", { answers: [] });
  replayed.length = 0;
  connector.onServerRequest((request) => replayed.push(request))();
  assert.deepEqual(replayed, []);
  connector.close();
});

test("secret replies require a secure browser and encrypted or loopback connector", async () => {
  globalThis.WebSocket = FakeSocket;
  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") socket.reply(message, initResponse);
    if (message.method === "thread/list") socket.reply(message, { data: [] });
  };
  for (const [endpoint, secure, allowed] of [
    ["https://box.example", false, false],
    ["http://box.example", true, false],
    ["http://127.0.0.1.example", true, false],
    ["http://localhost:7778", true, true],
    ["http://127.0.0.1", true, true],
    ["http://[::1]", true, true],
  ]) {
    globalThis.isSecureContext = secure;
    const connector = new Connector(endpoint, "token");
    await connector.request("thread/list", {});
    const socket = FakeSocket.instances.at(-1);
    let prompt;
    connector.onServerRequest((request) => {
      prompt = request;
    });
    socket.receive({
      id: 21,
      method: "shellGuard/requestSecret",
      params: { threadId: "t", kind: "gpgPassphrase" },
    });
    assert.equal(connector.respondSecret(prompt, ""), false);
    assert.equal(connector.respondSecret(prompt, "fixture"), allowed);
    if (!allowed) assert.equal(connector.respondSecret(prompt, null), true);
    assert.deepEqual(
      socket.sent.filter((frame) => frame.id === 21).map((frame) => frame.result),
      [
        {
          decision: allowed ? "provide" : "decline",
          secret: allowed ? "fixture" : null,
          reason: null,
        },
      ],
    );
    connector.close();
  }
});

test("prompt replay ends on thread eviction or physical channel replacement", async () => {
  globalThis.WebSocket = FakeSocket;
  const connector = new Connector("https://box.example", "token-1");
  const finishResume = deferred();
  const unsubscribeSent = deferred();
  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") socket.reply(message, initResponse);
    if (message.method === "thread/list") socket.reply(message, { data: [] });
    if (message.method === "thread/unsubscribe") unsubscribeSent.resolve(message);
  };
  await connector.request("thread/list", {});
  const socket = FakeSocket.instances[0];
  const approval = {
    id: 1,
    method: "item/fileChange/requestApproval",
    params: { threadId: "a", turnId: "turn1", itemId: "item1", reason: null, grantRoot: null },
  };
  socket.receive(approval);
  socket.receive({ ...approval, id: 2, params: { ...approval.params, threadId: "b" } });
  const retired = finishResume.promise.then(async () => {
    await connector.request("thread/unsubscribe", { threadId: "a" });
  });
  connector.retireThreadPrompts("a", retired);

  const ids = [];
  const leave = connector.onServerRequest(({ id }) => ids.push(id));
  assert.deepEqual(ids, [2]);
  socket.receive(approval);
  assert.deepEqual(ids, [2], "The old resume cannot restore an evicted prompt");

  finishResume.resolve();
  const unsubscribe = await unsubscribeSent.promise;
  socket.receive(approval);
  assert.deepEqual(ids, [2], "No prompt is delivered while unsubscribe is pending");
  socket.reply(unsubscribe, { status: "unsubscribed" });
  await retired;

  socket.receive(approval);
  socket.receive(approval);
  assert.deepEqual(ids, [2, 1], "A fresh resume can replay the prompt once");
  socket.receive({ method: "serverRequest/resolved", params: { threadId: "a", requestId: 1 } });
  leave();
  ids.length = 0;
  connector.onServerRequest(({ id }) => ids.push(id))();
  assert.deepEqual(ids, [2]);

  socket.close();
  await connector.request("thread/list", {});
  ids.length = 0;
  connector.onServerRequest(({ id }) => ids.push(id))();
  assert.deepEqual(ids, []);
  connector.close();
});

test("a silent thread sync retires a stalled socket without replaying a reply", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  globalThis.WebSocket = FakeSocket;
  const connector = new Connector("https://box.example", "token-1");
  const states = [];
  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") socket.reply(message, initResponse);
  };
  const stop = connector.connect((state) => states.push(state));
  try {
    await flush();
    const socket = FakeSocket.instances.at(-1);
    const params = { threadId: "t1", input: [{ type: "text", text: "hi", text_elements: [] }] };
    const reply = assert.rejects(connector.request("turn/start", params), { kind: "unknown" });
    const sync = assert.rejects(connector.request("thread/list", {}), { kind: "network" });
    await flush();
    t.mock.timers.tick(15_000);
    await flush();
    assert.equal(states.at(-1), "lost");
    await Promise.all([reply, sync]);
    t.mock.timers.tick(1000);
    await flush();
    assert.equal(states.at(-1), "open");
    const fresh = FakeSocket.instances.at(-1);
    assert.notEqual(fresh, socket);
    assert.ok(!fresh.sent.some((frame) => frame.method === "turn/start"));
    const retry = connector.request("turn/start", params);
    await flush();
    fresh.reply(fresh.sent.at(-1), { turn: { id: "retry" } });
    assert.equal((await retry).turn.id, "retry");
  } finally {
    stop();
    connector.close();
  }
});

test("a slow thread sync does not disconnect a responsive channel", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  globalThis.WebSocket = FakeSocket;
  const connector = new Connector("https://box.example", "token-1");
  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") socket.reply(message, initResponse);
  };
  try {
    const sync = connector.request("thread/list", {});
    await flush();
    const socket = FakeSocket.instances.at(-1);
    const reply = connector.request("turn/start", { threadId: "t1", input: [] });
    await flush();
    socket.reply(socket.sent.at(-1), { turn: { id: "ok" } });
    await reply;
    t.mock.timers.tick(15_000);
    await assert.rejects(sync);
    assert.equal(socket.readyState, FakeSocket.OPEN);
  } finally {
    connector.close();
  }
});

test("server restart resumes on fresh initialization or stops after three unavailable replies", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  globalThis.WebSocket = FakeSocket;
  const connector = new Connector("https://box.example", "token-1");
  let available = true;
  FakeSocket.onSend = (socket, message) => {
    if (message.method !== "initialize") return;
    if (available) socket.reply(message, initResponse);
    else
      socket.replyError(message, {
        code: -32000,
        message: "server unavailable",
        data: { status: 502 },
      });
  };
  const states = [];
  const stop = connector.connect((state) => states.push(state));
  try {
    await flush();
    FakeSocket.instances.at(-1).close(1012);
    await flush();
    assert.equal(states.at(-1), "reconnecting");
    t.mock.timers.tick(1000);
    await flush();
    assert.equal(states.at(-1), "open");

    FakeSocket.instances.at(-1).close(1012);
    available = false;
    await flush();
    for (const delay of [1000, 2000, 4000]) {
      t.mock.timers.tick(delay);
      await flush();
    }
    assert.equal(states.at(-1), "disconnected");
    t.mock.timers.tick(60_000);
    await flush();
    assert.equal(FakeSocket.instances.length, 5);
  } finally {
    stop();
    connector.close();
  }
});

test("401 refusal surfaces required state and mutations fail with unknownOutcome on disconnect", async () => {
  globalThis.WebSocket = FakeSocket;
  const connector = new Connector("https://box.example", "bad-token");
  const states = [];
  const sawRequired = deferred();
  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") {
      socket.replyError(message, {
        code: -32000,
        message: "A valid connector token is required.",
        data: { status: 401, outcome: "not_admitted" },
      });
    }
  };
  const stop = connector.connect((state) => {
    states.push(state);
    if (state === "required") sawRequired.resolve();
  });
  await sawRequired.promise;
  assert.ok(states.includes("required"));
  stop();
  connector.close();

  // Disconnect during in-flight mutation produces unknownOutcome
  const connector2 = new Connector("https://box.example", "good-token");
  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") socket.reply(message, initResponse);
    else if (message.method === "turn/start") queueMicrotask(() => socket.close());
  };
  await assert.rejects(
    connector2.request("turn/start", {
      threadId: "t1",
      input: [{ type: "text", text: "hi", text_elements: [] }],
    }),
    (err) =>
      err instanceof TransportError && err.kind === "unknown" && err.message === unknownOutcome,
  );
  connector2.close();
});

test("only saving hook trust has an unknown outcome on disconnect", async () => {
  globalThis.WebSocket = FakeSocket;
  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") socket.reply(message, initResponse);
    else if (message.id !== undefined) queueMicrotask(() => socket.close());
  };
  for (const [method, kind] of [
    ["hooks/list", "network"],
    ["hooks/trust", "unknown"],
  ]) {
    const connector = new Connector("https://box.example", "token-1");
    await assert.rejects(connector.request(method, { threadId: "t1" }), { kind });
    connector.close();
  }
});

test("native refusals retain their JSON-RPC data", async () => {
  globalThis.WebSocket = FakeSocket;
  const connector = new Connector("https://box.example", "token-1");
  const refusal = {
    code: -32600,
    message: "That thread has gone away.",
    data: { reason: "threadNotLoaded", threadId: "t1" },
  };
  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") socket.reply(message, initResponse);
    else if (message.method === "thread/backgroundTerminals/list")
      socket.replyError(message, refusal);
  };
  await assert.rejects(connector.request("thread/backgroundTerminals/list", { threadId: "t1" }), {
    kind: "refused",
    message: refusal.message,
    rpcError: refusal,
  });
  connector.close();
});

test("attachment-bearing turn/start uses a separate bulk channel", async () => {
  globalThis.WebSocket = FakeSocket;
  const connector = new Connector("https://box.example", "token-1");
  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") socket.reply(message, initResponse);
    else if (message.id !== undefined) socket.reply(message, { ok: true });
  };
  await connector.request("thread/list", {});
  await connector.request("turn/start", {
    threadId: "t1",
    input: [{ type: "image", url: "data:image/png;base64,AAAA" }],
  });
  assert.equal(FakeSocket.instances.length, 2);
  assert.equal(FakeSocket.instances[1].sent.at(-1).method, "turn/start");
  await connector.request("thread/queue/add", {
    threadId: "t1",
    input: [{ type: "file", name: "clip.mov", url: "data:video/quicktime;base64,AP8B" }],
  });
  assert.equal(FakeSocket.instances.at(-1).sent.at(-1).method, "thread/queue/add");
  assert.equal(FakeSocket.instances[0].sent.at(-1).method, "thread/list");
  connector.close();
});

test("HTTP resources send Mekugi-Protocol header and bearer token for content and image", async () => {
  const calls = [];
  globalThis.fetch = async (url, options) => {
    calls.push({ url: String(url), options });
    if (String(url).endsWith("/api/resources/content")) {
      return new Response(
        JSON.stringify({
          threadId: "t1",
          turnId: "turn1",
          item: { id: "i1", type: "agentMessage", text: "ok" },
        }),
        {
          status: 200,
          headers: { "Content-Type": "application/json" },
        },
      );
    }
    return new Response(new Uint8Array([1, 2, 3]), {
      status: 200,
      headers: { "Content-Type": "image/png" },
    });
  };

  const connector = new Connector("https://box.example", "tok");
  const content = await connector.resource("content", {
    thread: "t1",
    body: { thread: "t1", turnId: "turn1", itemId: "i1" },
  });
  assert.equal(content.item.id, "i1");

  const blob = await connector.resource("image", {
    thread: "t1",
    body: { itemId: "i1", index: 0, image: "abc" },
  });
  assert.equal(blob.size, 3);

  for (const call of calls) {
    assert.equal(call.options.headers["Mekugi-Protocol"], protocolVersion);
    assert.equal(call.options.headers.Authorization, "Bearer tok");
  }
  connector.close();
});

test("aborting thread/prediction/request sends thread/sample/cancel", async () => {
  globalThis.WebSocket = FakeSocket;
  const connector = new Connector("https://box.example", "token-1");
  let predictionRequestId = null;
  FakeSocket.onSend = (socket, message) => {
    if (message.method === "initialize") socket.reply(message, initResponse);
    else if (message.method === "thread/prediction/request") predictionRequestId = message.id;
    else if (message.method === "thread/sample/cancel") socket.reply(message, { canceled: true });
  };
  const controller = new AbortController();
  const pending = connector.request(
    "thread/prediction/request",
    { threadId: "t1", automatic: true },
    { signal: controller.signal },
  );
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.notEqual(predictionRequestId, null);
  controller.abort();
  await assert.rejects(pending, { kind: "canceled" });
  const cancel = FakeSocket.instances[0].sent.find((m) => m.method === "thread/sample/cancel");
  assert.deepEqual(cancel?.params, { requestId: predictionRequestId });
  connector.close();
});
