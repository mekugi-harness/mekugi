import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import {
  acpCatalogToModels,
  appendAcpUserMessage,
  applyAcpPermissionRequest,
  applyAcpPermissionResolved,
  applyAcpSessionUpdate,
  buildUnifiedDiffBlock,
  createAcpProjectionState,
  detectCodeModeCell,
  extractThoughtFirstLine,
  finalizeAcpStreaming,
  parseAcpFigureSegments,
  projectAcpToEntries,
} from "./acp-projection.ts";
import { AcpConnector, acpSubprotocol } from "./acp-transport.ts";
import { EMPTY_SELECTION, parseSelection, selectionHash } from "./transport.ts";

const origWebSocket = globalThis.WebSocket;
const origFetch = globalThis.fetch;

afterEach(() => {
  globalThis.WebSocket = origWebSocket;
  globalThis.fetch = origFetch;
});

test("parseAcpFigureSegments extracts standalone mekugi:figure links and keeps surrounding markdown", () => {
  const input = [
    "Here is the benchmark comparison:",
    "",
    "[Figure: Build Latency](mekugi:figure/fig_abc-1234)",
    "",
    "And a second chart:",
    "  [Throughput](mekugi:figure/tput_9999)  ",
    "Done.",
  ].join("\n");

  const segments = parseAcpFigureSegments(input);
  assert.deepEqual(segments, [
    { kind: "markdown", text: "Here is the benchmark comparison:" },
    { kind: "figure", id: "fig_abc-1234", label: "Figure: Build Latency" },
    { kind: "markdown", text: "And a second chart:" },
    { kind: "figure", id: "tput_9999", label: "Throughput" },
    { kind: "markdown", text: "Done." },
  ]);
});

test("parseAcpFigureSegments ignores figure links inside fenced code blocks and supports inline mekugi-figure fences", () => {
  const figJson = JSON.stringify({
    version: 1,
    type: "bar",
    title: "Latency",
    items: [{ label: "p50", value: 12 }],
  });
  const input = [
    "Example syntax:",
    "```markdown",
    "[Figure: Ignored](mekugi:figure/ignore_1234)",
    "```",
    "```mekugi-figure",
    figJson,
    "```",
    '<MekugiFigure id="tag_5678" label="Memory" />',
  ].join("\n");

  const segments = parseAcpFigureSegments(input);
  assert.equal(segments.length, 3);
  assert.equal(segments[0].kind, "markdown");
  assert.ok(segments[0].text.includes("ignore_1234"));
  assert.deepEqual(segments[1], { kind: "figure", raw: figJson });
  assert.deepEqual(segments[2], { kind: "figure", id: "tag_5678", label: "Memory" });
});

test("applyAcpSessionUpdate projects thought, tool_call, tool_call_update, plan, and streaming assistant chunks", () => {
  let state = createAcpProjectionState();
  state = appendAcpUserMessage(state, "Check test coverage and chart it");

  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_thought_chunk",
    content: { type: "text", text: "Let me inspect " },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_thought_chunk",
    content: { type: "text", text: "the repository first." },
  });

  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "plan",
    entries: [
      { content: "Run test suite", priority: "high", status: "in_progress" },
      { content: "Emit latency figure", status: "pending" },
    ],
  });

  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-1",
    title: "mekugi-devbox/exec",
    kind: "execute",
    status: "in_progress",
    rawInput: {
      code: "const res = await sh('bun test');\nconsole.log(res.stdout);",
      workdir: "/workspace/mekugi",
      box: "arch-dev",
    },
  });

  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call_update",
    toolCallId: "tc-1",
    status: "completed",
    rawOutput: {
      content: [{ type: "text", text: "256 pass\n0 fail" }],
    },
    content: [
      {
        type: "diff",
        path: "src/app.ts",
        oldText: "const v = 1;\n",
        newText: "const v = 2;\n",
      },
    ],
  });

  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "All tests pass.\n\n" },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text: "[Figure: Suite](mekugi:figure/suite_01)" },
  });

  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "current_mode_update",
    currentModeId: "code",
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "config_option_update",
    configOptions: [
      {
        id: "model",
        name: "Model",
        category: "model",
        currentValue: "gemini-3-pro",
        options: [{ value: "gemini-3-pro", name: "Gemini 3 Pro" }],
      },
    ],
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "available_commands_update",
    availableCommands: [{ name: "compact", description: "Reset context" }],
  });

  assert.equal(state.items.length, 5);
  assert.equal(state.items[0].kind, "user");
  assert.equal(state.items[1].kind, "thought");
  assert.equal(state.items[1].text, "Let me inspect the repository first.");
  assert.equal(state.items[1].streaming, false);

  assert.equal(state.items[2].kind, "plan");
  assert.equal(state.items[2].entries.length, 2);

  const tool = state.items[3];
  assert.equal(tool.kind, "tool_call");
  assert.equal(tool.status, "completed");
  assert.ok(tool.codeMode);
  assert.equal(tool.codeMode.mode, "exec");
  assert.equal(tool.codeMode.box, "arch-dev");
  assert.equal(tool.codeMode.workdir, "/workspace/mekugi");
  assert.equal(tool.codeMode.stdout, "256 pass\n0 fail");
  assert.equal(tool.codeMode.summary, "const res = await sh('bun test');");
  assert.equal(tool.diffs.length, 1);
  assert.equal(tool.diffs[0].path, "src/app.ts");
  assert.ok(tool.diffs[0].diff.includes("-const v = 1;"));
  assert.ok(tool.diffs[0].diff.includes("+const v = 2;"));

  const assistant = state.items[4];
  assert.equal(assistant.kind, "assistant");
  assert.equal(assistant.streaming, true);
  assert.deepEqual(assistant.segments, [
    { kind: "markdown", text: "All tests pass." },
    { kind: "figure", id: "suite_01", label: "Figure: Suite" },
  ]);

  assert.equal(state.modes?.currentModeId, "code");
  assert.equal(state.configOptions.length, 1);
  assert.equal(state.availableCommands[0].name, "compact");

  const finalized = finalizeAcpStreaming(state);
  assert.equal(finalized.items[4].kind, "assistant");
  assert.equal(finalized.items[4].streaming, false);
});

test("projectAcpToEntries projects thoughts with first-line label, figures, code mode, and streaming finals", () => {
  assert.equal(
    extractThoughtFirstLine("\n  **Inspecting bridge**\nMore detail"),
    "Inspecting bridge",
  );

  let state = createAcpProjectionState();
  state = appendAcpUserMessage(state, "Check latency");
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_thought_chunk",
    content: { type: "text", text: "First line summary\nSecond line details" },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    content: {
      type: "text",
      text: "Done.\n\n[Figure: Latency](mekugi:figure/fig_1)\n\nStreaming tail...",
    },
  });

  const entries = projectAcpToEntries(
    state,
    { fig_1: { status: "ready", raw: '{"version":1,"type":"bar","title":"Latency","items":[]}' } },
    "turn-1",
  );
  const reasoning = entries.find((e) => e.kind === "reasoning");
  assert.ok(reasoning);
  assert.equal(reasoning.values?.[0]?.label, "First line summary");
  const figureEntry = entries.find((e) => e.kind === "figure");
  assert.ok(figureEntry);
  assert.ok(figureEntry.text?.includes('"title":"Latency"'));
  const finalEntry = entries.findLast((e) => e.kind === "final");
  assert.ok(finalEntry);
  assert.equal(finalEntry.running, true);
});

test("acpCatalogToModels extracts structured models, efforts, and modes from configOptions", () => {
  const view = acpCatalogToModels({
    configOptions: [
      {
        id: "model",
        name: "Model",
        category: "model",
        currentValue: "gemini-4-carbon",
        options: [
          { value: "gemini-4-carbon", name: "Gemini 4 Carbon" },
          { value: "gemini-4-neon", name: "Gemini 4 Neon" },
        ],
      },
      {
        id: "thought_level",
        name: "Thought Level",
        category: "thought_level",
        currentValue: "high",
        options: [
          { value: "low", name: "Low" },
          { value: "high", name: "High" },
        ],
      },
      {
        id: "mode",
        name: "Mode",
        category: "mode",
        currentValue: "default",
        options: [{ value: "default", name: "Default" }],
      },
    ],
  });
  assert.equal(view.models.length, 2);
  assert.equal(view.currentModel, "gemini-4-carbon");
  assert.equal(view.currentEffort, "high");
  assert.equal(view.modes.length, 1);
  assert.equal(view.models[0].supportedReasoningEfforts?.length, 2);
});

test("detectCodeModeCell distinguishes Code Mode exec/wait calls from generic tools", () => {
  const execCell = detectCodeModeCell(
    "exec",
    "execute",
    { code: "// comment\nawait fs.readFile('a.txt')" },
    { stdout: "hello", stderr: "", exitCode: 0 },
  );
  assert.ok(execCell);
  assert.equal(execCell.mode, "exec");
  assert.equal(execCell.summary, "await fs.readFile('a.txt')");
  assert.equal(execCell.stdout, "hello");
  assert.equal(execCell.exitCode, 0);

  const waitCell = detectCodeModeCell(
    "mekugi-devbox/wait",
    "other",
    { job_id: "job-42" },
    "completed",
  );
  assert.ok(waitCell);
  assert.equal(waitCell.mode, "wait");
  assert.equal(waitCell.summary, "wait(job-42)");

  const generic = detectCodeModeCell("read_file", "read", { path: "README.md" }, "contents");
  assert.equal(generic, undefined);
});

test("buildUnifiedDiffBlock formats created and modified files", () => {
  const created = buildUnifiedDiffBlock("new.ts", null, "export const a = 1;");
  assert.equal(created.beforePath, undefined);
  assert.equal(created.afterPath, "new.ts");
  assert.ok(created.diff.includes("+export const a = 1;"));

  const modified = buildUnifiedDiffBlock("a.ts", "line1\nold\nline3", "line1\nnew\nline3");
  assert.equal(modified.beforePath, "a.ts");
  assert.ok(modified.diff.includes("-old"));
  assert.ok(modified.diff.includes("+new"));
});

test("permission state helpers deduplicate requests and resolve cleanly", () => {
  let state = createAcpProjectionState();
  const req = {
    requestId: "perm-1",
    agentId: "agy",
    sessionId: "sess-1",
    params: {
      sessionId: "sess-1",
      toolCall: { toolCallId: "tc-9", title: "mekugi-devbox/exec", kind: "execute" },
      options: [
        { optionId: "allow-once", name: "Allow once", kind: "allow_once" },
        { optionId: "reject-once", name: "Reject", kind: "reject_once" },
      ],
    },
  };

  state = applyAcpPermissionRequest(state, req);
  state = applyAcpPermissionRequest(state, req);
  assert.equal(state.pendingPermissions.length, 1);

  state = applyAcpPermissionResolved(state, "perm-1");
  assert.equal(state.pendingPermissions.length, 0);
});

test("ACP hash routes round-trip session and new composer URLs without affecting native routes", () => {
  assert.equal(EMPTY_SELECTION.newAcp, false);
  const sessionHash = selectionHash({
    machine: "arch-dev",
    acpAgent: "agy",
    acpSession: "sess_123",
  });
  assert.equal(sessionHash, "#machine=arch-dev&acp=agy&session=sess_123");
  assert.deepEqual(parseSelection(sessionHash), {
    machine: "arch-dev",
    newThread: false,
    session: undefined,
    agent: undefined,
    acpAgent: "agy",
    acpSession: "sess_123",
  });

  const newHash = selectionHash({
    machine: "arch-dev",
    acpAgent: "agy",
    newAcp: true,
  });
  assert.equal(newHash, "#machine=arch-dev&acp=agy&new=1");
  assert.deepEqual(parseSelection(newHash), {
    machine: "arch-dev",
    newThread: false,
    session: undefined,
    agent: undefined,
    acpAgent: "agy",
    newAcp: true,
  });
});

test("AcpConnector sends initialize with token, marks unsupported silently on 404 close, and fetches figures with Bearer auth", async () => {
  const sent = [];
  let requestedProtocol;
  let requestedUrl;

  class FakeAcpSocket extends EventTarget {
    static OPEN = 1;
    readyState = 0;
    protocol = acpSubprotocol;
    constructor(url, protocol) {
      super();
      requestedUrl = String(url);
      requestedProtocol = protocol;
      queueMicrotask(() => {
        this.readyState = 1;
        this.dispatchEvent(new Event("open"));
      });
    }
    send(raw) {
      const msg = JSON.parse(raw);
      sent.push(msg);
      if (msg.method === "initialize") {
        queueMicrotask(() => {
          this.dispatchEvent(
            new MessageEvent("message", {
              data: JSON.stringify({
                jsonrpc: "2.0",
                id: msg.id,
                result: {
                  protocolVersion: "1",
                  agents: [{ id: "agy", label: "Antigravity", kind: "agy", ready: true }],
                },
              }),
            }),
          );
        });
      }
    }
    close() {
      this.readyState = 3;
      this.dispatchEvent(new Event("close"));
    }
  }

  globalThis.WebSocket = FakeAcpSocket;
  const conn = new AcpConnector("https://box.example", "tok-secret");
  const states = [];
  const opened = new Promise((resolve) => {
    conn.connect(
      (state) => states.push(state),
      (info) => resolve(info),
    );
  });
  const init = await opened;
  assert.equal(requestedUrl, "wss://box.example/api/acp");
  assert.equal(requestedProtocol, "mekugi.acp.v1");
  assert.equal(sent[0].method, "initialize");
  assert.equal(sent[0].params.token, "tok-secret");
  assert.equal(init.agents[0].id, "agy");
  assert.ok(states.includes("open"));

  let fetchAuth;
  let fetchUrl;
  globalThis.fetch = async (url, initOpts) => {
    fetchUrl = String(url);
    fetchAuth = initOpts.headers.Authorization;
    return new Response('{"version":1,"type":"bar","title":"T","items":[]}', { status: 200 });
  };
  const fig = await conn.fetchFigure("fig_1234");
  assert.equal(fetchUrl, "https://box.example/api/acp/figures/fig_1234");
  assert.equal(fetchAuth, "Bearer tok-secret");
  assert.ok(fig.includes('"type":"bar"'));
  conn.close();

  // Verify silent unsupported state when WebSocket closes before opening (HTTP 404).
  class Failing404Socket extends EventTarget {
    static OPEN = 1;
    readyState = 0;
    protocol = "";
    constructor() {
      super();
      queueMicrotask(() => {
        this.readyState = 3;
        this.dispatchEvent(new Event("close"));
      });
    }
    close() {}
  }
  globalThis.WebSocket = Failing404Socket;
  const unsupportedConn = new AcpConnector("https://legacy.example", "tok");
  const finalState = await new Promise((resolve) => {
    unsupportedConn.connect((state) => {
      if (state === "unsupported") resolve(state);
    });
  });
  assert.equal(finalState, "unsupported");
  unsupportedConn.close();
});
