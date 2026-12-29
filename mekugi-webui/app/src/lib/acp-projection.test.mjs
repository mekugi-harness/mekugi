import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import schedule from "../../../../testdata/intelligent-ui-cards.json" with { type: "json" };
const projectAcpToEntries = (projection, figures, activeTurnId) =>
  projectAcpTranscript(projection, figures, activeTurnId).entries;

globalThis.location ??= new URL("http://localhost/");
globalThis.addEventListener ??= () => {};
const {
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
  projectAcpTranscript,
  snapshotItemsToProjectedItems,
} = await import("./acp-projection.ts");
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

test("Gemini search-wrapped figure links render once during streaming and replay", () => {
  const link =
    "[Figure: Architecture (branch)](https://www.google.com/search?q=mekugi:figure/fig_1234)";
  const text = link + "\n\nDetails";
  const raw = JSON.stringify({ type: "bar", title: "Architecture" });
  let live = createAcpProjectionState();
  for (const part of [text.slice(0, 42), text.slice(42)]) {
    live = applyAcpSessionUpdate(live, {
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: part },
    });
  }
  const items = snapshotItemsToProjectedItems([{ kind: "assistant", id: "reply", text }]);
  for (const state of [live, { ...createAcpProjectionState(), items }]) {
    const entries = projectAcpToEntries(state, { fig_1234: { status: "ready", raw } });
    assert.deepEqual(
      entries.map((entry) => [entry.kind, entry.text]),
      [
        ["figure", raw],
        ["final", "Details"],
      ],
    );
  }
  for (const example of [
    link.replace("google.com", "example.com"),
    link.replace("1234)", "1234&other=1)"),
    "See " + link,
  ]) {
    assert.deepEqual(parseAcpFigureSegments(example), [{ kind: "markdown", text: example }]);
  }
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

test("ACP recognizes ui.help but does not fold a view publication into help", () => {
  for (const code of ["text(ui.help())", "text(ui.help()); ui`<Text>Done</Text>`"]) {
    const state = applyAcpSessionUpdate(createAcpProjectionState(), {
      sessionUpdate: "tool_call",
      toolCallId: "help",
      title: "MCP Tool exec",
      kind: "execute",
      status: "completed",
      rawInput: { Arguments: { code }, ServerName: "mekugi-code-mode", ToolName: "exec" },
      rawOutput: "Wall time: 0.01 seconds\\nScript completed\\nOutput:\\nComponents",
    });
    const values = projectAcpToEntries(state, new Map())[0]?.values;
    assert.equal(
      values?.some((v) => v.label === "visualization capabilities"),
      !code.includes("Done"),
    );
  }
});

test("projectAcpToEntries projects agy MCP exec, list_boxes, figure.help, shell commands, patches, script failures, and emitted figures like Codex", () => {
  let state = createAcpProjectionState();
  state = appendAcpUserMessage(state, "Check repo and visualize");

  // 1. Non-exec MCP tool call (agy capitalized envelope) -> Call mekugi-devbox:list_boxes
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-list",
    title: "MCP Tool list_boxes",
    kind: "execute",
    status: "completed",
    rawInput: { Arguments: {}, ServerName: "mekugi-devbox", ToolName: "list_boxes" },
    rawOutput: "No boxes available",
  });

  // 2. Pure figure.help() check -> Checked visualization capabilities
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-help",
    title: "MCP Tool exec",
    kind: "execute",
    status: "completed",
    rawInput: {
      Arguments: JSON.stringify({ code: 'text(figure.help("bar"));' }),
      ServerName: "mekugi-devbox",
      ToolName: "exec",
    },
    rawOutput: "Wall time: 0.0142 seconds\nScript completed\nOutput:\nbar Ranked values",
  });

  // 3. Multi-command exec cell with template binding & wrapper -> Inspect / Search / Read + batchExit
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-cmds",
    title: "MCP Tool exec",
    kind: "execute",
    status: "completed",
    rawInput: {
      Arguments: {
        code: [
          'const repo = "/work/mekugi";',
          "const run = async (cmd) => await tools.exec_command({ cmd });",
          "await run(`git -C ${repo} status --short && rg figure src/`);",
          'await tools.exec_command({ cmd: "cat README.md", workdir: "/work/mekugi" });',
        ].join("\n"),
      },
      ServerName: "mekugi-devbox",
      ToolName: "exec",
    },
    rawOutput: "Wall time: 0.1284 seconds\nScript completed\nOutput:\nM a.ts",
  });

  // 5. Script failed -> Codex error entry with diagnostic tail
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-fail",
    title: "MCP Tool exec",
    kind: "execute",
    status: "completed",
    rawInput: {
      Arguments: { code: "fs.readText('x');" },
      ServerName: "mekugi-devbox",
      ToolName: "exec",
    },
    rawOutput:
      "Wall time: 0.0250 seconds\nScript failed:\nTypeError: fs.readText is not a function\n    at exec_main.mjs:1:4\nOutput:\nScript error:\nTypeError: fs.readText is not a function",
  });

  // 6. Emitted figure not embedded in assistant reply -> inline figure entry fallback
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-fig",
    title: "MCP Tool exec",
    kind: "execute",
    status: "completed",
    rawInput: {
      Arguments: { code: 'figure({ type: "bar", title: "Sizes", items: [] });' },
      ServerName: "mekugi-devbox",
      ToolName: "exec",
    },
    rawOutput:
      "Wall time: 0.0800 seconds\nScript completed\nOutput:\n[figure: bar]\nFigure saved. Embed it in your reply on its own line as [Figure: Sizes](mekugi:figure/fig_abc12345).",
  });

  const figJson = '{"version":1,"type":"bar","title":"Sizes","items":[{"label":"A","value":1}]}';
  const entries = projectAcpToEntries(state, {
    fig_abc12345: { status: "ready", raw: figJson },
  });

  const listEntry = entries.find((e) => e.itemId === "tc-list");
  assert.equal(listEntry?.values?.[0]?.verb, "Call");
  assert.equal(listEntry?.values?.[0]?.label, "mekugi-devbox:list_boxes");
  assert.deepEqual(listEntry.values[0].tail, ["No boxes available"]);
  assert.equal(listEntry.values[0].foldOutput, "auto");

  const helpEntry = entries.find((e) => e.itemId === "tc-help");
  assert.equal(helpEntry?.values?.[0]?.verb, "Checked");
  assert.equal(helpEntry?.values?.[0]?.label, "visualization capabilities");
  assert.equal(helpEntry?.values?.[0]?.duration, 14);

  const cmdsEntry = entries.find((e) => e.itemId === "tc-cmds");
  assert.equal(cmdsEntry?.values?.length, 4);
  assert.equal(cmdsEntry?.values?.[0]?.verb, "Inspect");
  assert.equal(cmdsEntry?.values?.[0]?.code, "git -C /work/mekugi status --short");
  assert.equal(cmdsEntry?.values?.[1]?.verb, "Search");
  assert.deepEqual(cmdsEntry?.values?.[1]?.search, { query: "figure", targets: ["src/"] });
  assert.equal(cmdsEntry?.values?.[2]?.verb, "Read");
  assert.deepEqual(cmdsEntry?.values?.[2]?.reads, [{ path: "README.md" }]);
  assert.equal(cmdsEntry?.values?.[3]?.batchExit, true);
  assert.equal(cmdsEntry?.values?.[3]?.duration, 128);

  const failEntry = entries.find((e) => e.itemId === "tc-fail");
  assert.equal(failEntry?.kind, "error");
  assert.equal(failEntry?.values?.[0]?.verb, "Error");
  assert.equal(failEntry?.values?.[0]?.label, "exec script failed");
  assert.ok(failEntry?.values?.[0]?.tail?.some((l) => l.includes("fs.readText")));

  const figExecEntry = entries.find((e) => e.itemId === "tc-fig");
  assert.equal(figExecEntry?.values?.[0]?.verb, "Run JavaScript");
  assert.equal(figExecEntry?.values?.[0]?.label, undefined);
  assert.equal(figExecEntry?.values?.[0]?.tail, undefined);
  const inlineFig = entries.find((e) => e.kind === "figure");
  assert.equal(inlineFig?.text, figJson);
});

test("projectAcpToEntries guards against false figure extraction, third-party exec tools, truncated script errors, and commented calls", () => {
  let state = createAcpProjectionState();

  // 1) Third-party MCP tool named `exec` without `code` must stay `Call docker:exec`, not Code Mode.
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-docker",
    title: "MCP Tool exec",
    status: "completed",
    rawInput: {
      ServerName: "docker",
      ToolName: "exec",
      Arguments: { container: "web", command: ["ls"] },
    },
    rawOutput: "index.html",
  });

  // 2) Arbitrary stdout mentioning `[Figure: ...](mekugi:figure/...)` must NOT emit inline figure cards.
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-cat-fig",
    title: "MCP Tool exec",
    status: "completed",
    rawInput: {
      ServerName: "mekugi-devbox",
      ToolName: "exec",
      Arguments: { code: 'await tools.exec_command({ cmd: "cat notes.md" });' },
    },
    rawOutput:
      "Wall time: 0.02 seconds\nScript completed\nOutput:\nExample link: [Figure: Demo](mekugi:figure/fig_fake99)",
  });

  // 3) scriptFailed preserves errorText even when stdout has >12 lines.
  const longOut = Array.from({ length: 20 }, (_, i) => `log line ${i + 1}`).join("\n");
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-long-fail",
    title: "MCP Tool exec",
    status: "completed",
    rawInput: {
      ServerName: "mekugi-devbox",
      ToolName: "exec",
      Arguments: { code: "throw new Error('boom');" },
    },
    rawOutput: `Wall time: 0.05 seconds\nScript failed:\nReferenceError: boom is not defined\n  at exec_main.mjs:1:1\nOutput:\n${longOut}`,
  });

  // 4) Commented-out and quoted tool calls are ignored, `$run` wrappers work, and diff duplicates are suppressed.
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-comments",
    title: "MCP Tool exec",
    status: "completed",
    rawInput: {
      ServerName: "mekugi-devbox",
      ToolName: "exec",
      Arguments: {
        code: [
          '// await tools.exec_command({ cmd: "rm -rf /" });',
          'const hint = "fs.rm(\\"nope.ts\\")";',
          "const $run = async (cmd) => await tools.exec_command({ cmd });",
          'await $run("git status");',
        ].join("\n"),
      },
    },
    rawOutput: "Wall time: 0.03 seconds\nScript completed\nOutput:\nclean",
  });

  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-dedup-fs",
    title: "MCP Tool exec",
    status: "completed",
    rawInput: {
      ServerName: "mekugi-devbox",
      ToolName: "exec",
      Arguments: {
        code: 'await fs.writeFile("a.ts", "new", "utf8");',
      },
    },
    content: [{ type: "diff", path: "a.ts", oldText: "old", newText: "new" }],
    rawOutput: "Wall time: 0.02 seconds\nScript completed",
  });

  const entries = projectAcpToEntries(state, {
    fig_fake99: { status: "ready", raw: '{"version":1,"type":"bar","title":"Fake","items":[]}' },
  });

  const dockerEntry = entries.find((e) => e.itemId === "tc-docker");
  assert.equal(dockerEntry?.values?.[0]?.verb, "Call");
  assert.equal(dockerEntry?.values?.[0]?.label, "docker:exec");

  assert.equal(
    entries.some((e) => e.kind === "figure"),
    false,
  );

  const failEntry = entries.find((e) => e.itemId === "tc-long-fail");
  assert.equal(failEntry?.kind, "error");
  assert.equal(failEntry?.values?.[0]?.tail?.[0], "ReferenceError: boom is not defined");

  const commentsEntry = entries.find((e) => e.itemId === "tc-comments");
  assert.equal(commentsEntry?.values?.length, 1);
  assert.equal(commentsEntry?.values?.[0]?.verb, "Inspect");
  assert.equal(commentsEntry?.values?.[0]?.code, "git status");

  const fsEntry = entries.find((e) => e.itemId === "tc-dedup-fs");
  assert.equal(fsEntry?.values?.length, 1);
  assert.equal(fsEntry?.values?.[0]?.verb, "Edit");
  assert.equal(fsEntry?.values?.[0]?.path, "a.ts");
});

test("a Devbox call distinguishes pending details, a missing receipt and a late command", () => {
  let state = createAcpProjectionState();
  const call = devboxExec("delayed", undefined);
  const row = () => projectAcpToEntries(state).flatMap((entry) => entry.values ?? [])[0];
  state = applyAcpSessionUpdate(state, {
    ...call,
    sessionUpdate: "tool_call",
    status: "in_progress",
  });
  assert.equal(row().label, "Devbox · Waiting for command details");
  state = applyAcpSessionUpdate(state, {
    ...call,
    sessionUpdate: "tool_call_update",
    status: "completed",
  });
  assert.equal(row().label, "Devbox · Command unavailable");
  state = applyAcpSessionUpdate(state, {
    ...devboxExec("delayed", 'text(await tools.exec_command({cmd:"git status"}))'),
    sessionUpdate: "tool_call_update",
    status: "completed",
  });
  assert.match(JSON.stringify(projectAcpToEntries(state)), /git status/);
  assert.doesNotMatch(JSON.stringify(projectAcpToEntries(state)), /Command unavailable/);
});

function devboxExec(toolCallId, code) {
  return {
    toolCallId,
    title: "Mekugi Devbox: exec",
    status: "completed",
    rawInput: { ServerName: "Mekugi Devbox", ToolName: "exec", Arguments: { code } },
  };
}

test("Gemini Devbox groups labeled multiline reads and searches live and on reopen", async () => {
  const { groupTools } = await import("./tool-activity.ts");
  const files = [
    "internal/acpbridge/figures.go",
    "internal/acpbridge/gemini/provider.ts",
    "internal/acpbridge/gemini/devbox-mcp.ts",
    "mekugi-webui/app/src/lib/gemini-extension-bridge.ts",
  ];
  const cmd = [
    'echo "=== figures.go ==="',
    "cat internal/acpbridge/figures.go",
    'echo "=== provider.ts ==="',
    "cat internal/acpbridge/gemini/provider.ts",
    'echo "=== devbox-mcp.ts ==="',
    "cat internal/acpbridge/gemini/devbox-mcp.ts",
    'echo "=== gemini-extension-bridge.ts (head 80) ==="',
    "head -n 80 mekugi-webui/app/src/lib/gemini-extension-bridge.ts",
    'echo "=== acpbridge key symbols ==="',
    'rg -n "^func |^type " internal/acpbridge/runtime.go internal/acpbridge/figures.go',
  ].join("\n");
  const tool = {
    ...devboxExec("inspect", "text(await tools.exec_command({ cmd: String.raw`" + cmd + "` }));"),
    rawOutput: {
      text: "Wall time: 0.04 seconds\nScript completed\nOutput:\n=== figures.go ===\n...",
    },
  };
  const started = applyAcpSessionUpdate(createAcpProjectionState(), {
    sessionUpdate: "tool_call",
    toolCallId: tool.toolCallId,
    title: tool.title,
    kind: "execute",
    status: "in_progress",
  });
  const live = applyAcpSessionUpdate(started, { sessionUpdate: "tool_call_update", ...tool });
  const items = snapshotItemsToProjectedItems([
    { kind: "tool", id: tool.toolCallId, toolKind: "execute", ...tool },
  ]);
  for (const state of [live, { ...createAcpProjectionState(), items }]) {
    const [entry] = projectAcpToEntries(state);
    const steps = entry.values.filter((v) => !v.batchExit);
    assert.deepEqual(
      steps.map((v) => v.verb),
      ["Read", "Read", "Read", "Read", "Search"],
    );
    assert.deepEqual(
      steps.flatMap((v) => v.reads ?? []),
      files.map((path) => ({ path })),
    );
    assert.deepEqual(steps.at(-1).search, {
      query: "^func |^type ",
      targets: ["internal/acpbridge/runtime.go", "internal/acpbridge/figures.go"],
    });
    const { grouped } = groupTools([{ entry, id: entry.itemId }], [""], "default", (e) => e);
    assert.deepEqual(
      [...grouped[0].activity.counts],
      [
        ["read step", 4],
        ["search step", 1],
      ],
    );
    assert.equal(entry.values.at(-1).tail, undefined);
  }
});

test("Gemini waits without arguments have a label on replay and after reconciliation", () => {
  const tool = {
    toolCallId: "wait-1",
    status: "completed",
    title: "Mekugi Devbox: wait",
    rawInput: { ServerName: "Mekugi Devbox", ToolName: "wait", Arguments: {} },
  };
  const items = snapshotItemsToProjectedItems([{ kind: "tool", id: "wait-1", ...tool }]);
  const live = applyAcpSessionUpdate(createAcpProjectionState(), {
    sessionUpdate: "tool_call",
    ...devboxExec(tool.toolCallId, undefined),
  });
  const updated = applyAcpSessionUpdate(live, { sessionUpdate: "tool_call_update", ...tool });
  for (const state of [updated, { ...createAcpProjectionState(), items }]) {
    assert.equal(projectAcpToEntries(state)[0].values[0].label, "Wait");
  }
});

test("Devbox hides only the injected sandbox declaration and treats argv as data", () => {
  const preamble = [
    "const sbx = Object.freeze({",
    '  list: () => tools.sbx_call({op: "list"}),',
    '  get: (name) => tools.sbx_call({op: "get", name}),',
    "});",
  ].join("\n");
  const script = "text(await sbx.list());";
  const userCode = 'const sbx = Object.freeze({ title: "});" });\ntext(sbx.title);';
  const path = "file; echo '=== title ==='";
  const code = [
    "// @exec: {}\n" + preamble + "\n// mekugi-chat:0123456789abcdef01234567\n" + script,
    userCode,
    preamble + "\nawait tools.exec_command({argv: " + JSON.stringify(["cat", path]) + "});",
  ];
  const items = snapshotItemsToProjectedItems(
    code.map((source, i) => ({
      kind: "tool",
      id: "sbx-" + i,
      toolKind: "execute",
      ...devboxExec("sbx-" + i, source),
    })),
  );
  const [js, user, read] = projectAcpToEntries({ ...createAcpProjectionState(), items });
  assert.equal(items[0].rawInput.Arguments.code, code[0]);
  assert.equal(items[0].codeMode.summary, script);
  assert.equal(js.values[0].code, "// @exec: {}\n" + script);
  assert.equal(user.values[0].code, userCode);
  assert.deepEqual(read.values[0].reads, [{ path }]);
});

test("ACP shell receipts omit only literal headings and keep the command outcome", () => {
  const command = [
    "# heading before a read",
    String.raw`printf '\n=== First ===\n'; cat 'a;b.txt'`,
    String.raw`printf '%s\n' '### second ###' && head -n 4 b.txt`,
    String.raw`echo -e "\n--- Source ---"; rg 'if' src`,
    'echo "Files:"; ls',
  ].join("\n");
  const items = snapshotItemsToProjectedItems(
    [0, 2].map((exitCode) => ({
      kind: "tool",
      id: "receipt-" + exitCode,
      title: "MCP Tool exec",
      status: "completed",
      mekugiOps: [{ kind: "run", command, exitCode, output: exitCode ? "ls: missing" : "data" }],
    })),
  );
  const [ok, failed] = projectAcpToEntries({ ...createAcpProjectionState(), items });
  assert.deepEqual(
    ok.values.map((v) => v.verb),
    ["Read", "Search", "List"],
  );
  assert.deepEqual(ok.values[0].reads, [{ path: "a;b.txt" }, { path: "b.txt" }]);
  assert.equal(ok.values.at(-1).tail, undefined);
  assert.deepEqual(
    failed.values.slice(0, -1).map((v) => v.verb),
    ["Read", "Read", "Search", "List"],
  );
  const exit = failed.values.at(-1);
  assert.equal(exit.batchExit, true);
  assert.equal(exit.exitCode, 2);
  assert.equal(exit.failed, true);
  assert.deepEqual(exit.tail, ["ls: missing"]);
});

function acpExecutionSteps(title) {
  const state = applyAcpSessionUpdate(createAcpProjectionState(), {
    sessionUpdate: "tool_call",
    toolCallId: "cmd",
    title,
    kind: "execute",
    status: "completed",
  });
  return projectAcpToEntries(state)[0].values.filter((v) => !v.batchExit);
}

test("ACP execute uses Bash words for section labels, patterns and literal filenames", () => {
  const steps = acpExecutionSteps(
    [
      'echo "Git status"; git status',
      "printf 'Source files\\n'; cat -n *.go src/{a,b}.ts",
      "echo --- && rg 'if|while' . 2>/dev/null || true",
      'echo "Build checks passed."',
    ].join("\n"),
  );
  assert.deepEqual(
    steps.map((v) => v.verb),
    ["Inspect", "Read", "Search"],
  );
  assert.deepEqual(steps[1].reads, [{ path: "*.go" }, { path: "src/{a,b}.ts" }]);
  assert.deepEqual(steps[2].search, { query: "if|while", targets: ["."] });
});

test("ACP execute keeps real output visible and does not split opaque shell scripts", () => {
  for (const print of [
    'echo "=== HEADER ===" > out',
    'echo "=== $USER ==="',
    'echo "$(cat a)"',
    'echo "---" *.txt "---"',
    'echo "---" {one,two} "---"',
    'printf "=== %d ===" 42',
    'printf "=== title ===" 2>/dev/null',
    'echo "=== TITLE ===" | head',
    String.raw`printf '%s\n' "$USER"`,
    "echo done",
  ]) {
    const steps = acpExecutionSteps(print + "\ncat notes.txt");
    assert.deepEqual(
      steps.map((v) => v.verb),
      ["Ran", "Read"],
      print,
    );
    assert.equal(steps[0].code, print);
  }
  assert.deepEqual(
    acpExecutionSteps('echo "=== A ==="; echo "=== B ==="').map((v) => v.verb),
    ["Ran", "Ran"],
  );
  assert.deepEqual(acpExecutionSteps("cat a |\nhead")[0].reads, [{ path: "a" }]);
  assert.deepEqual(acpExecutionSteps("cat a \\\n b")[0].reads, [{ path: "a" }, { path: "b" }]);
  for (const script of [
    'echo "=== A ==="',
    "if true; then\ncat a\nfi",
    "cat <<EOF\ncat a\nEOF",
    "echo 'one\ncat a\ntwo'",
    "cat 'unfinished\ncat b",
    'cat "$(make-path)"',
    "cat a > copy",
    "cat a | tee copy",
    "cat a || touch missing",
    "cat {a,$(make-path)}.go",
    "cat a 2> errors.log",
    "cat a & cat b",
  ]) {
    const steps = acpExecutionSteps(script);
    assert.deepEqual(
      steps.map((v) => [v.verb, v.code]),
      [["Ran", script]],
    );
  }
});

test("projectAcpToEntries classifies piped inspection commands, fs calls, and builtin tools for Codex hierarchy and suppresses unmatched JSON tails", async () => {
  const { groupTools, activitySummary } = await import("./tool-activity.ts");
  let state = createAcpProjectionState();
  state = appendAcpUserMessage(state, "Inspect repo");

  // Piped inspection commands with 2>/dev/null, 2>&1, | head, | sed, and echo --- delimiters.
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-piped",
    title: "MCP Tool exec",
    status: "completed",
    rawInput: {
      ServerName: "mekugi-code-mode",
      ToolName: "exec",
      Arguments: {
        code: [
          "await tools.exec_command({ cmd: \"rg -n 'figure' src/ 2>/dev/null | head -n 40 && echo --- && ls -la figures 2>&1 | head -n 10 && echo --- && cat globals.rs | sed -n 35,70p\" });",
        ].join("\n"),
      },
    },
    rawOutput: "Wall time: 0.04 seconds\nScript completed\nOutput:\nline1\nline2",
  });

  // Mixed fs + shell cell printing single-line JSON summary must extract fs Edit and NOT pop open unmatched JSON tail.
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-mixed",
    title: "MCP Tool exec",
    status: "completed",
    rawInput: {
      ServerName: "mekugi-code-mode",
      ToolName: "exec",
      Arguments: {
        code: [
          'await fs.writeFile("/tmp/a.txt", "hello");',
          'await utils.replaceFile("/tmp/a.txt", "hello", "mekugi");',
          'const sh = await tools.exec_command({ cmd: "uname -sr" });',
          'text(JSON.stringify({ afterReplace: "mekugi", sh }));',
        ].join("\n"),
      },
    },
    rawOutput:
      'Wall time: 0.08 seconds\nScript completed\nOutput:\n{"afterReplace":"mekugi","sh":{"output":"Linux"}}',
  });

  // Builtin ACP read + execute tools map to Codex Read + Inspect and collapse via groupTools.
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-builtin-read",
    title: "File docs/adr/0004.md",
    kind: "read",
    status: "completed",
    rawOutput: "line1\nline2\nline3",
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-builtin-exec",
    title: "git status -sb",
    kind: "execute",
    status: "completed",
    rawOutput: "## feat/webui-acp",
  });

  const entries = projectAcpToEntries(state, {});

  const piped = entries.find((e) => e.itemId === "tc-piped");
  assert.deepEqual(
    piped?.values?.map((v) => v.verb),
    ["Search", "List", "Read", "Ran"],
  );
  assert.equal(piped?.values?.[3]?.batchExit, true);

  let runningState = createAcpProjectionState();
  runningState = applyAcpSessionUpdate(runningState, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-running-batch",
    title: "MCP Tool exec",
    kind: "execute",
    status: "in_progress",
    rawInput: {
      Arguments: {
        code: `await tools.exec_command({ cmd: "cargo test && git add src/lib.rs && git commit -m 'msg'" });`,
      },
      ServerName: "mekugi-devbox",
      ToolName: "exec",
    },
  });
  const runningBatch = projectAcpToEntries(runningState, {}).find(
    (e) => e.itemId === "tc-running-batch",
  );
  assert.equal(runningBatch?.values?.length, 4);
  assert.deepEqual(
    runningBatch?.values?.slice(0, 3).map((v) => ({
      verb: v.verb,
      pending: v.pending,
      running: v.running,
    })),
    [
      { verb: "Run", pending: true, running: false },
      { verb: "Stage", pending: true, running: false },
      { verb: "Commit", pending: true, running: false },
    ],
  );
  assert.equal(runningBatch?.values?.[3]?.batchExit, true);
  assert.equal(runningBatch?.values?.[3]?.running, true);
  assert.equal(piped?.values?.[3]?.tail, undefined);

  const mixed = entries.find((e) => e.itemId === "tc-mixed");
  assert.deepEqual(
    mixed?.values?.map((v) => v.verb),
    ["Edit", "Inspect", "Ran"],
  );
  assert.equal(mixed?.values?.[0]?.label, "×2");
  assert.equal(mixed?.values?.[2]?.tail, undefined);

  const builtinRead = entries.find((e) => e.itemId === "tc-builtin-read");
  assert.equal(builtinRead?.values?.[0]?.verb, "Read");
  assert.deepEqual(builtinRead?.values?.[0]?.reads, [{ path: "docs/adr/0004.md" }]);
  assert.equal(builtinRead?.values?.[0]?.exitCode, 0);

  const builtinExec = entries.find((e) => e.itemId === "tc-builtin-exec");
  assert.equal(builtinExec?.values?.[0]?.verb, "Inspect");
  assert.equal(builtinExec?.values?.[0]?.exitCode, 0);

  const rows = [builtinRead, builtinExec].map((entry, idx) => ({ entry, id: `r-${idx}` }));
  const { grouped } = groupTools(rows, ["", ""], "auto", (e) => e);
  assert.equal(grouped.length, 1);
  assert.equal(activitySummary(grouped[0].activity), "1 read step · 1 inspection step");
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
  let dispatched = false;
  const prompt = conn.request(
    "session/prompt",
    {},
    {
      onSent: () => {
        assert.equal(sent.at(-1).method, "session/prompt");
        dispatched = true;
        conn.close();
      },
    },
  );
  await assert.rejects(prompt);
  assert.ok(dispatched);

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

test("projectAcpTranscript projects send_message_to_user_async and request_user_input_async with settlement", () => {
  const frozenPreview = JSON.stringify({
    version: 1,
    type: "status",
    title: "Linux",
    items: [{ label: "amd64", state: "passed" }],
  });

  let state = createAcpProjectionState();
  state = appendAcpUserMessage(state, "Deploy build");

  // Mid-turn async update via send_message_to_user_async.
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-msg-1",
    title: "MCP Tool send_message_to_user_async",
    status: "completed",
    rawInput: {
      server: "mekugi-code-mode",
      tool: "send_message_to_user_async",
      args: { message: "Builds passed; ready for target choice." },
    },
    rawOutput: { content: [{ type: "text", text: '{"accepted":true}' }] },
  });

  // Async question with preview_figure via request_user_input_async.
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-ask-1",
    title: "MCP Tool request_user_input_async",
    status: "completed",
    rawInput: {
      server: "mekugi-code-mode",
      tool: "request_user_input_async",
      args: {
        questions: [
          {
            header: "Target",
            question: "Which target should we deploy?",
            options: [
              { label: "Linux", recommended: true },
              { label: "macOS", preview: "arm64 bundle" },
            ],
          },
        ],
      },
    },
    rawOutput: {
      content: [
        {
          type: "text",
          text: JSON.stringify({
            ids: ["q1"],
            preview_figures: { "q1:0": frozenPreview },
          }),
        },
      ],
    },
  });

  const beforeAnswer = projectAcpTranscript(state, new Map(), undefined, "sess-1");
  const msgEntry = beforeAnswer.entries.find((e) => e.kind === "final");
  assert.equal(msgEntry?.text, "Builds passed; ready for target choice.");
  const askEntry = beforeAnswer.entries.find((e) => e.kind === "question");
  assert.equal(askEntry?.values?.[0]?.verb, "Ask");
  assert.equal(beforeAnswer.questions.length, 1);
  assert.equal(beforeAnswer.questions[0].questions[0].id, "q1");
  assert.deepEqual(beforeAnswer.questions[0].questions[0].options?.[0]?.preview, {
    kind: "figure",
    figure: frozenPreview,
  });
  assert.deepEqual(beforeAnswer.questions[0].questions[0].options?.[1]?.preview, {
    kind: "text",
    text: "arm64 bundle",
  });

  // Answering via <question_answers> settles the prompt and renders a question_reply entry.
  state = appendAcpUserMessage(
    state,
    '<question_answers>[{"id":"q1","choice":1,"note":"ship now"}]</question_answers>',
  );
  const afterAnswer = projectAcpTranscript(state, new Map(), undefined, "sess-1");
  assert.equal(afterAnswer.questions.length, 0);
  const replyEntry = afterAnswer.entries.find((e) => e.kind === "question_reply");
  assert.ok(replyEntry);
  assert.ok(replyEntry.text?.includes("Linux: ship now"));
});

test("snapshotItemsToProjectedItems projects structured mekugiOps without AST guessing", () => {
  const items = snapshotItemsToProjectedItems([
    {
      kind: "user",
      id: "u-0",
      text: "Check and edit hello.txt",
    },
    {
      kind: "tool",
      id: "tool:tc-1",
      toolCallId: "tc-1",
      name: "call_mcp_tool",
      title: "MCP Tool exec",
      status: "completed",
      rawInput: {
        ServerName: "mekugi-code-mode",
        ToolName: "exec",
        Arguments: { code: "// unparseable or dynamic code" },
      },
      rawOutput: "Wall time: 0.01s\nScript completed",
      mekugiOps: [
        { kind: "read", path: "notes.txt" },
        { kind: "read", path: "hello.txt" },
        {
          kind: "edit",
          path: "hello.txt",
          op: "update",
          diff: "@@ -1,1 +1,1 @@\n-old\n+new\n",
          added: 1,
          removed: 1,
        },
        { kind: "run", command: "echo ok", exitCode: 0, output: "ok\n" },
        { kind: "figure", id: "fig_deadbeef12345678", title: "Metrics" },
      ],
    },
  ]);

  const proj = {
    ...createAcpProjectionState(),
    items,
    seq: items.length,
  };
  const figs = new Map([
    [
      "fig_deadbeef12345678",
      { status: "ready", raw: '{"version":1,"type":"metrics","title":"Metrics","items":[]}' },
    ],
  ]);
  const res = projectAcpTranscript(proj, figs, undefined, "sess-1");
  const toolEntry = res.entries.find((e) => e.kind === "tool");
  assert.ok(toolEntry);
  assert.equal(toolEntry.values?.length, 3);
  assert.equal(toolEntry.values?.[0]?.verb, "Read");
  assert.equal(toolEntry.values?.[1]?.verb, "Edit");
  assert.equal(toolEntry.values?.[1]?.kind, "op");
  assert.equal(toolEntry.values?.[1]?.label, "+1 −1");
  assert.equal(toolEntry.values?.[2]?.verb, "Ran");
  assert.equal(toolEntry.values?.[2]?.kind, "op");
  assert.equal(toolEntry.values?.[2]?.exitCode, 0);
  const figEntry = res.entries.find((e) => e.kind === "figure");
  assert.ok(figEntry);
});

test("projectCodeModeReceiptOps classifies rg, mcat ranges, find, fd, mfinspect, msymbol, and skills-mgr and suppresses quiet tails", async () => {
  const { groupTools } = await import("./tool-activity.ts");
  const items = snapshotItemsToProjectedItems([
    { kind: "user", id: "u-0", text: "Inspect usage files" },
    {
      kind: "tool",
      id: "tool:tc-inspect",
      toolCallId: "tc-inspect",
      name: "call_mcp_tool",
      title: "MCP Tool exec",
      status: "completed",
      rawInput: { ServerName: "mekugi-code-mode", ToolName: "exec", Arguments: { code: "" } },
      mekugiOps: [
        {
          kind: "run",
          command: "rg -n -i 'provider.?usage|usage.?card' mekugi-webui/app/src/",
          exitCode: 0,
          output: "line1\nline2\nline3\nline4\nline5\nline6\n",
        },
        {
          kind: "run",
          command: "mcat --number mekugi-webui/app/src/lib/acp.svelte.ts 275:320",
          exitCode: 0,
          output: "275\tfoo\n",
        },
        {
          kind: "run",
          command: "find mekugi-webui/app/src -name '*.test.*'",
          exitCode: 0,
          output: "a.test.mjs\n",
        },
        {
          kind: "run",
          command: "fd -e svelte Sidebar mekugi-webui/app/src",
          exitCode: 0,
          output: "Sidebar.svelte\n",
        },
        {
          kind: "run",
          command: "mfinspect mekugi-webui/app/src/lib/usage.ts",
          exitCode: 0,
          output: "1-20 fn\n",
        },
        {
          kind: "run",
          command: "msymbol refs mekugi-webui/app/src/lib/usage.ts buildSidebarUsageState",
          exitCode: 0,
          output: "ref1\n",
        },
        {
          kind: "run",
          command: "skills-mgr get commit",
          exitCode: 0,
          output: "# Commit\n",
        },
        {
          kind: "run",
          command: "rg --files mekugi-webui/app/src/lib",
          exitCode: 0,
          output: "usage.ts\n",
        },
      ],
    },
    {
      kind: "tool",
      id: "tool:tc-fail-rg",
      toolCallId: "tc-fail-rg",
      name: "call_mcp_tool",
      title: "MCP Tool exec",
      status: "completed",
      rawInput: { ServerName: "mekugi-code-mode", ToolName: "exec", Arguments: { code: "" } },
      mekugiOps: [
        {
          kind: "run",
          command: "rg -n 'missing' src/",
          exitCode: 2,
          output: "rg: src/: No such file or directory\n",
        },
      ],
    },
    {
      kind: "tool",
      id: "tool:tc-mut-find",
      toolCallId: "tc-mut-find",
      name: "call_mcp_tool",
      title: "MCP Tool exec",
      status: "completed",
      rawInput: { ServerName: "mekugi-code-mode", ToolName: "exec", Arguments: { code: "" } },
      mekugiOps: [
        {
          kind: "run",
          command: "find tmp -name '*.tmp' -delete",
          exitCode: 0,
        },
      ],
    },
  ]);

  const proj = { ...createAcpProjectionState(), items, seq: items.length };
  const res = projectAcpTranscript(proj, new Map(), undefined, "sess-1");

  const inspectEntry = res.entries.find((e) => e.itemId === "tc-inspect");
  assert.ok(inspectEntry);
  assert.equal(inspectEntry.kind, "tool");
  const vals = inspectEntry.values ?? [];
  assert.equal(vals.length, 8);
  assert.deepEqual(vals[0]?.search, {
    query: "provider.?usage|usage.?card",
    targets: ["mekugi-webui/app/src/"],
  });
  assert.equal(vals[0]?.verb, "Search");
  assert.equal(vals[0]?.tail, undefined, "quiet Search receipt should not show inline output tail");
  assert.equal(vals[1]?.verb, "Read");
  assert.deepEqual(vals[1]?.reads, [
    { path: "mekugi-webui/app/src/lib/acp.svelte.ts", ranges: ["275:320"] },
  ]);
  assert.equal(vals[1]?.tail, undefined);
  assert.equal(vals[2]?.verb, "Search");
  assert.deepEqual(vals[2]?.search, { query: "*.test.*", targets: ["mekugi-webui/app/src"] });
  assert.equal(vals[3]?.verb, "Search");
  assert.deepEqual(vals[3]?.search, { query: "Sidebar", targets: ["mekugi-webui/app/src"] });
  assert.equal(vals[4]?.verb, "Inspect");
  assert.deepEqual(vals[4]?.reads, [{ path: "mekugi-webui/app/src/lib/usage.ts" }]);
  assert.equal(vals[5]?.verb, "Search");
  assert.equal(vals[6]?.verb, "Skill");
  assert.deepEqual(vals[6]?.reads, [{ path: "commit", nonFile: true }]);
  assert.equal(vals[7]?.verb, "List");
  assert.deepEqual(vals[7]?.reads, [{ path: "mekugi-webui/app/src/lib" }]);

  // Verify tool-activity groups the receipt inspection entry cleanly.
  const rows = [{ entry: inspectEntry, id: inspectEntry.itemId }];
  const { grouped } = groupTools(rows, [""], "default", (e) => e);
  assert.ok(grouped[0]?.activity, "classified receipt inspections should group in default mode");
  assert.equal(grouped[0].activity.counts.get("search step"), 4);
  assert.equal(grouped[0].activity.counts.get("read step"), 1);
  assert.equal(grouped[0].activity.counts.get("inspection step"), 1);
  assert.equal(grouped[0].activity.counts.get("skill step"), 1);
  assert.equal(grouped[0].activity.counts.get("list step"), 1);

  // Failed rg retains its inline error tail.
  const failEntry = res.entries.find((e) => e.itemId === "tc-fail-rg");
  assert.equal(failEntry?.kind, "error");
  assert.equal(failEntry?.values?.[0]?.verb, "Search");
  assert.equal(failEntry?.values?.[0]?.failed, true);
  assert.deepEqual(failEntry?.values?.[0]?.tail, ["rg: src/: No such file or directory"]);

  // Mutating find stays Ran, never Search.
  const mutEntry = res.entries.find((e) => e.itemId === "tc-mut-find");
  assert.equal(mutEntry?.values?.[0]?.verb, "Ran");
});

test("projectCodeModeReceiptOps keeps succeeded reads/edits non-failed when outer cell or later run fails", () => {
  const items = snapshotItemsToProjectedItems([
    { kind: "user", id: "u-0", text: "Edit and check" },
    {
      kind: "tool",
      id: "tool:tc-fail-run",
      toolCallId: "tc-fail-run",
      name: "call_mcp_tool",
      title: "MCP Tool exec",
      status: "failed",
      rawInput: {
        ServerName: "mekugi-code-mode",
        ToolName: "exec",
        Arguments: { code: "await utils.replaceFile('a.ts', 'x', 'y');" },
      },
      rawOutput: "Wall time: 0.4s\nScript completed",
      mekugiOps: [
        { kind: "read", path: "notes.txt" },
        { kind: "read", path: "a.ts" },
        { kind: "edit", path: "a.ts", op: "update", added: 1, removed: 0 },
        { kind: "run", command: "echo ok", exitCode: 0, output: "ok\n" },
        { kind: "run", command: "bun run check", exitCode: 1, output: "error TS1234\n" },
      ],
    },
    {
      kind: "tool",
      id: "tool:tc-script-throw",
      toolCallId: "tc-script-throw",
      name: "call_mcp_tool",
      title: "MCP Tool exec",
      status: "failed",
      rawInput: {
        ServerName: "mekugi-code-mode",
        ToolName: "exec",
        Arguments: { code: "await fs.readFile('notes.txt', 'utf8'); throw new Error('boom');" },
      },
      rawOutput: "Wall time: 0.1s\nScript failed:\nError: boom",
      mekugiOps: [
        { kind: "read", path: "notes.txt" },
        { kind: "read", path: "a.ts" },
        { kind: "edit", path: "a.ts", op: "update", added: 2, removed: 1 },
      ],
    },
  ]);

  const proj = { ...createAcpProjectionState(), items, seq: items.length };
  const res = projectAcpTranscript(proj, new Map(), undefined, "sess-1");

  const failRun = res.entries.find((e) => e.itemId === "tc-fail-run");
  assert.ok(failRun);
  assert.equal(failRun.kind, "error");
  assert.equal(failRun.values?.length, 4);
  assert.equal(failRun.values?.[0]?.verb, "Read");
  assert.equal(failRun.values?.[0]?.failed, false);
  assert.equal(failRun.values?.[1]?.verb, "Edit");
  assert.equal(failRun.values?.[1]?.failed, false);
  assert.equal(failRun.values?.[2]?.verb, "Ran");
  assert.equal(failRun.values?.[2]?.failed, false);
  assert.equal(failRun.values?.[2]?.exitCode, 0);
  assert.equal(failRun.values?.[3]?.verb, "Ran");
  assert.equal(failRun.values?.[3]?.failed, true);
  assert.equal(failRun.values?.[3]?.exitCode, 1);

  const scriptThrow = res.entries.find((e) => e.itemId === "tc-script-throw");
  assert.ok(scriptThrow);
  assert.equal(scriptThrow.kind, "error");
  assert.equal(scriptThrow.values?.length, 3);
  assert.equal(scriptThrow.values?.[0]?.verb, "Read");
  assert.equal(scriptThrow.values?.[0]?.failed, false);
  assert.equal(scriptThrow.values?.[1]?.verb, "Edit");
  assert.equal(scriptThrow.values?.[1]?.failed, false);
  assert.equal(scriptThrow.values?.[2]?.kind, "error");
  assert.equal(scriptThrow.values?.[2]?.verb, "Error");
  assert.equal(scriptThrow.values?.[2]?.failed, true);
});

test("projectCodeModeReceiptOps maps add to Create, suppresses read-before-edit, and collapses consecutive same-file edits", async () => {
  const { isEditEntry } = await import("./kinds.ts");
  const items = snapshotItemsToProjectedItems([
    { kind: "user", id: "u-0", text: "Apply fix" },
    {
      kind: "tool",
      id: "tool:tc-create-and-replace",
      toolCallId: "tc-create-and-replace",
      name: "call_mcp_tool",
      title: "MCP Tool exec",
      status: "completed",
      rawInput: {
        ServerName: "mekugi-code-mode",
        ToolName: "exec",
        Arguments: { code: "// create + replaceFile x2" },
      },
      rawOutput: "Wall time: 0.1s\nScript completed",
      mekugiOps: [
        {
          kind: "edit",
          path: "internal/acpbridge/managed_sessions.go",
          op: "add",
          diff: "@@ -0,0 +1,173 @@\n+package acpbridge",
          added: 173,
          removed: 0,
        },
        { kind: "read", path: "./internal/acpbridge/config.go" },
        {
          kind: "edit",
          path: "internal/acpbridge/config.go",
          op: "update",
          diff: "@@ -1,1 +1,2 @@\n+import",
          added: 1,
          removed: 0,
        },
        { kind: "read", path: "internal/acpbridge/config.go" },
        {
          kind: "edit",
          path: "internal/acpbridge/config.go",
          op: "update",
          diff: "@@ -10,15 +11,31 @@\n+updated",
          added: 31,
          removed: 15,
        },
      ],
    },
    {
      kind: "tool",
      id: "tool:tc-create-then-edit",
      toolCallId: "tc-create-then-edit",
      name: "call_mcp_tool",
      title: "MCP Tool exec",
      status: "completed",
      rawInput: {
        ServerName: "mekugi-code-mode",
        ToolName: "exec",
        Arguments: { code: "// writeFile + replaceFile on new file" },
      },
      rawOutput: "Wall time: 0.1s\nScript completed",
      mekugiOps: [
        { kind: "edit", path: "new.go", op: "add", diff: "@@ 1 @@", added: 10, removed: 0 },
        { kind: "read", path: "new.go" },
        { kind: "edit", path: "new.go", op: "update", diff: "@@ 2 @@", added: 2, removed: 1 },
      ],
    },
    {
      kind: "tool",
      id: "tool:tc-failed-replace-keeps-read",
      toolCallId: "tc-failed-replace-keeps-read",
      name: "call_mcp_tool",
      title: "MCP Tool exec",
      status: "failed",
      rawInput: {
        ServerName: "mekugi-code-mode",
        ToolName: "exec",
        Arguments: { code: "await utils.replaceFile('missing-match.go', 'nope', 'yes');" },
      },
      rawOutput: "Wall time: 0.05s\nScript failed:\nError: expected 1 match, got 0",
      mekugiOps: [
        { kind: "read", path: "missing-match.go" },
        { kind: "read", path: "./missing-match.go" },
      ],
    },
    {
      kind: "tool",
      id: "tool:tc-separated-edits",
      toolCallId: "tc-separated-edits",
      name: "call_mcp_tool",
      title: "MCP Tool exec",
      status: "completed",
      rawInput: {
        ServerName: "mekugi-code-mode",
        ToolName: "exec",
        Arguments: { code: "// edit, run, edit + standalone reads" },
      },
      rawOutput: "Wall time: 0.2s\nScript completed",
      mekugiOps: [
        { kind: "read", path: "readme.md" },
        { kind: "read", path: "./readme.md" },
        { kind: "read", path: "a.go" },
        { kind: "edit", path: "a.go", op: "update", added: 2, removed: 0 },
        { kind: "run", command: "echo ok", exitCode: 0, output: "ok\n" },
        { kind: "read", path: "a.go" },
        { kind: "edit", path: "a.go", op: "update", added: 3, removed: 1 },
        { kind: "edit", path: "a.go", op: "delete" },
      ],
    },
  ]);

  const proj = { ...createAcpProjectionState(), items, seq: items.length };
  const res = projectAcpTranscript(proj, new Map(), undefined, "sess-1");

  const cell1 = res.entries.find((e) => e.itemId === "tc-create-and-replace");
  assert.ok(cell1);
  assert.equal(isEditEntry(cell1), true);
  assert.equal(cell1.values?.length, 2);
  assert.equal(cell1.values?.[0]?.verb, "Create");
  assert.equal(cell1.values?.[0]?.path, "internal/acpbridge/managed_sessions.go");
  assert.equal(cell1.values?.[0]?.label, "+173 −0");
  assert.equal(cell1.values?.[1]?.verb, "Edit");
  assert.equal(cell1.values?.[1]?.path, "internal/acpbridge/config.go");
  assert.equal(cell1.values?.[1]?.label, "+32 −15 · ×2");
  assert.equal(cell1.values?.[1]?.code, "@@ -1,1 +1,2 @@\n+import\n@@ -10,15 +11,31 @@\n+updated");

  const cell2 = res.entries.find((e) => e.itemId === "tc-create-then-edit");
  assert.ok(cell2);
  assert.equal(cell2.values?.length, 1);
  assert.equal(cell2.values?.[0]?.verb, "Create");
  assert.equal(cell2.values?.[0]?.label, "+12 −1 · ×2");
  assert.equal(cell2.values?.[0]?.code, "@@ 1 @@\n@@ 2 @@");

  const failedReplace = res.entries.find((e) => e.itemId === "tc-failed-replace-keeps-read");
  assert.ok(failedReplace);
  assert.equal(failedReplace.values?.length, 2);
  assert.equal(failedReplace.values?.[0]?.verb, "Read");
  assert.deepEqual(failedReplace.values?.[0]?.reads, [{ path: "missing-match.go" }]);
  assert.equal(failedReplace.values?.[1]?.verb, "Error");

  const separated = res.entries.find((e) => e.itemId === "tc-separated-edits");
  assert.ok(separated);
  assert.deepEqual(
    separated.values?.map((v) => v.verb),
    ["Read", "Edit", "Ran", "Edit", "Delete"],
  );
  assert.deepEqual(separated.values?.[0]?.reads, [{ path: "readme.md" }]);
  assert.equal(separated.values?.[1]?.label, "+2 −0");
  assert.equal(separated.values?.[3]?.label, "+3 −1");
});

test("projectAcpTranscript projects native mekugiItems through stream itemToEntry and native joinsEdit/mergeEdits", async () => {
  const { joinsEdit, mergeEdits } = await import("./kinds.ts");
  const items = snapshotItemsToProjectedItems([
    { kind: "user", id: "u-0", text: "Edit and inspect" },
    {
      kind: "tool",
      id: "tool:tc-native",
      toolCallId: "tc-native",
      name: "call_mcp_tool",
      title: "MCP Tool exec",
      status: "completed",
      rawInput: {
        ServerName: "mekugi-code-mode",
        ToolName: "exec",
        Arguments: { code: "// dynamic" },
      },
      rawOutput: "Wall time: 0.02s\nScript completed",
      mekugiItems: [
        {
          type: "fileChange",
          id: "cm-edit-0",
          status: "completed",
          changes: [
            {
              path: "internal/acpbridge/managed_sessions.go",
              kind: { type: "add" },
              diff: "@@ -0,0 +1,2 @@\n+package acpbridge\n+type S struct{}\n",
            },
          ],
        },
        {
          type: "fileChange",
          id: "cm-edit-1",
          status: "completed",
          changes: [
            {
              path: "internal/acpbridge/config.go",
              kind: { type: "update", move_path: null },
              diff: "@@ -1,1 +1,2 @@\n+import\n",
            },
          ],
        },
        {
          type: "fileChange",
          id: "cm-edit-2",
          status: "completed",
          changes: [
            {
              path: "internal/acpbridge/config.go",
              kind: { type: "update", move_path: null },
              diff: "@@ -10,1 +11,2 @@\n-old\n+new1\n+new2\n",
            },
          ],
        },
        {
          type: "commandExecution",
          id: "cm-cmd-3",
          command: "bash -lc 'rg needle src/'",
          cwd: "/workspace",
          processId: null,
          source: "agent",
          status: "completed",
          commandActions: [
            { type: "search", command: "rg needle src/", query: "needle", path: "src/" },
          ],
          aggregatedOutput: null,
          exitCode: 1,
          durationMs: null,
        },
        {
          type: "functionCallOutput",
          id: "code-mode-figure:fig_native12345678",
          name: "figure",
          namespace: "functions",
          output: '{"version":1,"type":"metrics","title":"Metrics","items":[]}',
        },
        {
          type: "functionCallOutput",
          id: "code-mode-figure:fig_embedded123456",
          name: "figure",
          namespace: "functions",
          output: '{"version":1,"type":"metrics","title":"Dup","items":[]}',
        },
        {
          type: "functionCallOutput",
          id: "code-mode-error:6",
          name: "exec",
          namespace: "functions",
          output: "Error: boom",
        },
      ],
    },
    {
      kind: "assistant",
      id: "a-1",
      text: "Here is the figure:\n\n[Figure: Dup](mekugi:figure/fig_embedded123456)",
    },
  ]);

  const proj = { ...createAcpProjectionState(), items, seq: items.length };
  const figs = new Map([
    [
      "fig_embedded123456",
      { status: "ready", raw: '{"version":1,"type":"metrics","title":"Dup","items":[]}' },
    ],
  ]);
  const res = projectAcpTranscript(proj, figs, undefined, "sess-1");

  const editEntries = res.entries.filter((e) => e.itemId?.startsWith("tc-native:cm-edit-"));
  assert.equal(editEntries.length, 3);
  assert.equal(editEntries[0].values?.[0]?.verb, "Create");
  assert.equal(editEntries[0].values?.[0]?.label, "+2 −0");
  assert.equal(editEntries[0].content, undefined);
  assert.equal(joinsEdit(editEntries[1], editEntries[2]), true);
  const merged = mergeEdits([editEntries[1], editEntries[2]]);
  assert.equal(merged.values?.[0]?.verb, "Edit");
  assert.equal(merged.values?.[0]?.label, "+3 −1 · ×2");

  const searchEntry = res.entries.find((e) => e.itemId === "tc-native:cm-cmd-3");
  assert.ok(searchEntry);
  assert.equal(searchEntry.values?.[0]?.verb, "Search");

  const figEntries = res.entries.filter((e) => e.kind === "figure");
  // fig_native12345678 renders once inline; fig_embedded123456 is deduplicated so it only renders in assistant reply.
  assert.equal(figEntries.length, 2);

  const errEntry = res.entries.find((e) => e.itemId === "tc-native:code-mode-error:6");
  assert.ok(errEntry);
  assert.equal(errEntry.kind, "error");
  assert.equal(errEntry.values?.[0]?.label, "exec script failed");
});

test("projects String.raw template variables inside Promise.allSettled exec_command without Run JavaScript fallback", () => {
  const events = [
    {
      sessionUpdate: "tool_call",
      toolCallId: "tc_raw_1",
      title: "Mekugi Devbox: exec",
      kind: "execute",
      status: "completed",
      rawInput: {
        ServerName: "Mekugi Devbox",
        ToolName: "exec",
        Arguments: {
          code: [
            "const readCmd = String.raw`ls -la /mnt/imgpack`;",
            "const statsCmd = String.raw`find /mnt/imgpack -maxdepth 2`;",
            "const [rRes, sRes] = await Promise.allSettled([",
            "  tools.exec_command({ cmd: readCmd, yield_time_ms: 10000 }),",
            "  tools.exec_command({ cmd: statsCmd, yield_time_ms: 15000 }),",
            "]);",
            "text(rRes.status === 'fulfilled' ? rRes.value : rRes.reason);",
          ].join("\n"),
        },
      },
      rawOutput: { text: "Wall time: 0.05 seconds\nScript completed\nOutput:\nok" },
    },
  ];
  let state = createAcpProjectionState();
  state = appendAcpUserMessage(state, "Check imgpack");
  for (const ev of events) state = applyAcpSessionUpdate(state, ev);
  const entries = projectAcpToEntries(state);
  const json = JSON.stringify(entries);
  assert.ok(!json.includes("Run JavaScript"), "must not fall back to Run JavaScript: " + json);
  assert.ok(
    json.includes("/mnt/imgpack"),
    "must project the resolved String.raw shell commands: " + json,
  );
});

test("projectAcpTranscript projects schedule_wakeup, scheduled_wakeup, and switch_project", () => {
  const futureIso = "2026-12-28T12:00:00.000Z";
  const events = [
    {
      sessionUpdate: "tool_call_update",
      toolCallId: "tc-wake",
      title: "MCP Tool schedule_wakeup",
      status: "completed",
      rawInput: {
        ServerName: "Mekugi Devbox",
        ToolName: "schedule_wakeup",
        Arguments: { after: "30m", reason: "Check CI run" },
      },
      rawOutput: { text: JSON.stringify({ id: "w1", at: futureIso }) },
    },
    {
      sessionUpdate: "tool_call_update",
      toolCallId: "wakeup:scheduled_wakeup:w1",
      name: "scheduled_wakeup",
      title: "MCP Tool scheduled_wakeup",
      status: "completed",
      rawOutput: { at: futureIso, reason: "Check CI run" },
    },
    {
      sessionUpdate: "tool_call_update",
      toolCallId: "tc-switch",
      title: "MCP Tool switch_project",
      status: "completed",
      rawInput: {
        ServerName: "Mekugi Devbox",
        ToolName: "switch_project",
        Arguments: { cwd: "/home/yusing/projects/mekugi" },
      },
      rawOutput: { text: "Project: /home/yusing/projects/mekugi" },
    },
  ];
  let state = createAcpProjectionState();
  state = appendAcpUserMessage(state, "Schedule a check and switch repos");
  for (const ev of events) state = applyAcpSessionUpdate(state, ev);
  const entries = projectAcpToEntries(state);
  const values = entries.flatMap((e) => e.values ?? []);
  const sched = values.find((v) => v.verb === "Schedule");
  const resume = values.find((v) => v.verb === "Resume");
  const sw = values.find((v) => v.verb === "Switch");
  assert.ok(sched, "expected Schedule row");
  assert.ok(sched.label.includes("Wake-up scheduled for") && sched.label.includes("Check CI run"));
  assert.ok(resume, "expected Resume row");
  assert.ok(resume.label.includes("Woke up at") && resume.label.includes("Check CI run"));
  assert.ok(sw, "expected Switch row");
  assert.equal(sw.label, "/home/yusing/projects/mekugi");
});

test("exec and wait receipts retain async questions and messages across the visible tail", () => {
  const items = [
    { type: "agentMessage", delivery: "async", id: "m0", text: "Ready" },
    {
      type: "agentMessage",
      delivery: "async",
      id: "m1",
      questions: [
        {
          id: "q5",
          question: "Target?",
          options: [
            { label: "Linux", preview: { kind: "text", text: "amd64" }, recommended: true },
          ],
        },
      ],
    },
    {
      type: "agentMessage",
      delivery: "async",
      id: "m2",
      questions: [{ id: "q6", question: "Deploy?", options: null }],
    },
  ];
  let state = appendAcpUserMessage(createAcpProjectionState(), "Build");
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "cell",
    title: "MCP Tool wait",
    status: "completed",
    mekugiItems: items,
  });
  const before = projectAcpTranscript(state, new Map());
  assert.deepEqual(
    before.entries.slice(-3).map((e) => e.kind),
    ["final", "question", "question"],
  );
  assert.equal(before.entries.at(-3).text, "Ready");
  assert.equal(before.questions[0].questions[0].options[0].preview.text, "amd64");
  state = appendAcpUserMessage(
    state,
    '<question_answers>[{"id":"q5","choice":1}]</question_answers>',
  );
  for (const tail of [1, undefined]) {
    const after = projectAcpTranscript(state, new Map(), undefined, "session", tail);
    assert.deepEqual(
      after.questions.map((c) => c.questions[0].id),
      ["q6"],
    );
    assert.equal(after.entries.at(-1).kind, "question_reply");
  }
});

test("nested receipts keep one admitted question body on replay, never in reply labels", () => {
  const figure = JSON.stringify(schedule.view);
  const body = "```mekugi-view\n" + figure + "\n```";
  const title = "Which runner?";
  const preview = { kind: "figure", figure };
  const tool = {
    toolCallId: "cell",
    title: "MCP Tool exec",
    status: "completed",
    rawOutput: { text: '{"ids":["q42","q43"]}' },
    mekugiItems: [
      { type: "agentMessage", delivery: "async", id: "update", text: "Comparison ready." },
      {
        type: "agentMessage",
        delivery: "async",
        id: "ask",
        text: body,
        questions: [
          { id: "q42", question: title, options: [{ label: "Parallel", preview }] },
          { id: "q43", question: "Rebuild?", options: null },
        ],
      },
    ],
  };
  for (const state of [
    applyAcpSessionUpdate(createAcpProjectionState(), { sessionUpdate: "tool_call", ...tool }),
    {
      ...createAcpProjectionState(),
      items: snapshotItemsToProjectedItems([{ ...tool, kind: "tool", id: "cell" }]),
    },
  ]) {
    const result = projectAcpTranscript(state, {});
    assert.deepEqual(
      result.entries.map((e) => e.kind),
      ["final", "question"],
    );
    assert.equal(result.entries[0].text, "Comparison ready.");
    const [summary, second] = result.entries[1].values[0].questions;
    assert.equal(summary.text, body + "\n\n" + title);
    assert.equal(summary.question, title);
    assert.equal(second.text ?? second.question, "Rebuild?");
    const [first] = result.questions[0].questions;
    assert.equal(first.question, title);
    assert.equal(first.text, undefined);
    const hidden = appendAcpUserMessage(state, "What about lint?");
    const paged = projectAcpTranscript(hidden, {}, undefined, "build", 1);
    assert.deepEqual(
      paged.entries.map((e) => e.kind),
      ["user"],
    );
    assert.equal(paged.questions[0].questions[0].text, summary.text);
    assert.deepEqual(first.options[0].preview, preview);
    const answered = appendAcpUserMessage(
      state,
      '<question_answers>[{"id":"q42","choice":1}]</question_answers>',
    );
    for (const tail of [1, undefined]) {
      const after = projectAcpTranscript(answered, {}, undefined, "build", tail);
      assert.deepEqual(
        after.questions[0].questions.map((q) => q.id),
        ["q43"],
      );
      const anchor = after.entries.at(-1).questionReply;
      assert.equal(anchor.items[0].label, title);
      assert.equal(anchor.targetItemId, result.entries[1].itemId);
    }
  }
});

function directQuestion(rawOutput, status = "completed") {
  const state = applyAcpSessionUpdate(createAcpProjectionState(), {
    sessionUpdate: "tool_call",
    toolCallId: "ask",
    title: "MCP Tool request_user_input_async",
    status,
    rawInput: {
      server: "mekugi-code-mode",
      tool: "request_user_input_async",
      args: {
        questions: [
          {
            question: "Which runner?",
            options: [{ label: "Parallel", preview_figure: schedule.view }],
          },
        ],
      },
    },
    rawOutput,
  });
  return appendAcpUserMessage(state, "Keep working.");
}

test("direct ACP history cannot invent question IDs or introduce views from arguments", () => {
  for (const state of [
    directQuestion(undefined),
    directQuestion({ ids: [] }),
    directQuestion({ ids: ["q2", "q3"] }),
    directQuestion({ ids: ["q0"] }),
    directQuestion({ ids: ["q2"], isError: true }),
    directQuestion({ ids: ["q2"] }, "in_progress"),
    directQuestion({ ids: ["q2"] }, "failed"),
  ]) {
    for (const tail of [1, undefined])
      assert.deepEqual(projectAcpTranscript(state, {}, undefined, "build", tail).questions, []);
  }
  const saved = directQuestion({ text: '{"ids":["q2"]}' });
  const [question] = projectAcpTranscript(saved, {}).questions[0].questions;
  assert.equal(question.id, "q2");
  assert.equal(question.options[0].preview, undefined);
  const source = "```mekugi-figure\n" + JSON.stringify(schedule.view) + "\n```";
  assert.deepEqual(parseAcpFigureSegments(source), [{ kind: "markdown", text: source }]);
  const message = source.replace("mekugi-figure", "mekugi-view");
  for (const accepted of [true, false]) {
    const state = applyAcpSessionUpdate(createAcpProjectionState(), {
      sessionUpdate: "tool_call",
      toolCallId: "message",
      status: "completed",
      title: "MCP Tool send_message_to_user_async",
      rawInput: {
        server: "mekugi-code-mode",
        tool: "send_message_to_user_async",
        args: { message },
      },
      rawOutput: { accepted },
    });
    const entry = projectAcpToEntries(state, {}).find((e) => e.kind === "final");
    assert.equal(
      entry?.text,
      accepted ? message.replace("mekugi-view", "mekugi\\-view") : undefined,
    );
  }
});

test("ACP answer patches resume by item, ignore stale revisions and request a snapshot on gaps", () => {
  const seed = {
    kind: "assistant",
    id: "a-1",
    text: "",
    streaming: true,
    generation: 2,
    sequence: 7,
    ui: { revision: 3, view: "金額: 42" },
  };
  let state = { ...createAcpProjectionState(), items: snapshotItemsToProjectedItems([seed]) };
  const update = {
    sessionUpdate: "agent_message_chunk",
    itemId: seed.id,
    streaming: true,
    generation: 2,
    sequence: 8,
    ui: { revision: 4, start: 8, remove: 2, insert: "40" },
  };
  let gaps = 0;
  const recover = () => gaps++;
  const key = projectAcpToEntries(state, {}).at(-1).itemId;
  state = applyAcpSessionUpdate(state, update, recover);
  assert.equal(projectAcpToEntries(state, {}).at(-1).itemId, key);
  assert.equal(projectAcpToEntries(state, {}).at(-1).ui.view, "金額: 40");
  assert.equal(applyAcpSessionUpdate(state, update, recover), state);
  assert.equal(applyAcpSessionUpdate(state, { ...update, sequence: 10 }, recover), state);
  assert.equal(gaps, 1);
  const next = applyAcpSessionUpdate(
    state,
    {
      ...update,
      generation: 3,
      sequence: 1,
      reset: true,
      ui: undefined,
      content: { type: "text", text: "Corrected" },
    },
    recover,
  );
  assert.equal(next.items[0].ui, undefined);
  assert.equal(next.items[0].text, "Corrected");
  assert.notEqual(projectAcpToEntries(next, {}).at(-1).itemId, key);
  assert.equal(applyAcpSessionUpdate(next, update, recover), next);
  assert.equal(gaps, 1);
});

test("ACP keeps a provisional view after a standalone figure and across tool updates", () => {
  const view = '{"type":"ui","version":1}';
  const update = {
    sessionUpdate: "agent_message_chunk",
    itemId: "a-0",
    generation: 1,
    sequence: 1,
    streaming: true,
    content: { type: "text", text: "[Chart](mekugi:figure/fig_abcd1234)\n" },
    ui: { revision: 1, start: 0, remove: 0, insert: view },
  };
  let state = applyAcpSessionUpdate(createAcpProjectionState(), update);
  assert.equal(projectAcpToEntries(state, {}).at(-1).ui.view, view);
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "later",
    title: "Later",
  });
  state = applyAcpSessionUpdate(state, {
    ...update,
    sequence: 2,
    ui: undefined,
    clear: true,
    streaming: false,
    content: { type: "text", text: "Done" },
  });
  assert.equal(state.items.length, 2);
  assert.equal(state.items[0].ui, undefined);
  assert.equal(state.items[0].text, update.content.text + "Done");
});
