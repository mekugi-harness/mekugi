import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, waitFor, within } from "storybook/test";
import {
  appendAcpUserMessage,
  applyAcpPermissionRequest,
  applyAcpSessionUpdate,
  createAcpProjectionState,
  finalizeAcpStreaming,
  snapshotItemsToProjectedItems,
} from "../src/lib/acp-projection";
import schedule from "../../../testdata/intelligent-ui-cards.json";
import AcpThreadFixture from "./AcpThreadFixture.svelte";

const sampleFigureJson = JSON.stringify({
  version: 1,
  type: "bar",
  title: "ACP Bridge Latency by Operation",
  unit: "ms",
  note: "Measured over local Tailscale connector.",
  items: [
    { label: "session/list", value: 18 },
    { label: "session/load", value: 42 },
    { label: "exec cell", value: 85 },
  ],
});

const tinyPngBase64 =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

function buildIdleProjection() {
  let state = createAcpProjectionState();
  state = appendAcpUserMessage(
    state,
    "Inspect the ACP bridge tests and chart the latency breakdown.",
    [{ data: tinyPngBase64, mimeType: "image/png" }],
  );
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_thought_chunk",
    content: {
      type: "text",
      text: "I will run the focused package test suite through Code Mode and summarize the timings in a figure.",
    },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    content: {
      type: "text",
      text: "I found the latency report.\n<follow_up_actions><action>Open report</action></follow_up_actions>",
    },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-exec-1",
    title: "MCP Tool exec",
    kind: "execute",
    status: "completed",
    rawInput: {
      ServerName: "mekugi-devbox",
      ToolName: "exec",
      Arguments: {
        box: "arch-dev",
        workdir: "/home/yusing/projects/mekugi",
        code: "const out = await tools.exec_command({ cmd: 'go test ./apps/mekugi/internal/acpbridge/...' });\ntext(out);",
      },
    },
    rawOutput:
      "Wall time: 0.1450 seconds\nScript completed\nOutput:\nok  github.com/mekugi-harness/mekugi/apps/mekugi/internal/acpbridge  0.145s",
    content: [
      {
        type: "diff",
        path: "mekugi-tui/apps/mekugi/internal/acpbridge/bridge.go",
        oldText: "const maxBufferedUpdates = 256\n",
        newText: "const maxBufferedUpdates = 512\n",
      },
    ],
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    content: {
      type: "text",
      text: [
        "All `acpbridge` tests pass on `arch-dev`. Here is the measured latency breakdown:",
        "",
        "[Figure: ACP Bridge Latency](mekugi:figure/acp_lat_01)",
        "",
        "Increasing `maxBufferedUpdates` to `512` gives reconnecting browsers headroom during long turns.",
      ].join("\n"),
    },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "config_option_update",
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
          { value: "medium", name: "Medium" },
          { value: "high", name: "High" },
        ],
      },
      {
        id: "mode",
        name: "Mode",
        category: "mode",
        currentValue: "default",
        options: [
          { value: "default", name: "Default" },
          { value: "auto", name: "Auto" },
        ],
      },
    ],
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "usage_update",
    used: 19655,
    size: 1048576,
  });
  return finalizeAcpStreaming(state);
}

function buildActiveWithPermissionProjection() {
  let state = createAcpProjectionState();
  state = appendAcpUserMessage(state, "Deploy the updated connector configuration to arch-dev.");
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "plan",
    entries: [
      { content: "Validate connector config", priority: "high", status: "completed" },
      { content: "Reload systemd user unit", priority: "high", status: "in_progress" },
      { content: "Verify /api/acp handshake", status: "pending" },
    ],
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_thought_chunk",
    content: {
      type: "text",
      text: "Config validation succeeded; requesting approval before restarting the connector service.",
    },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-exec-2",
    title: "mekugi-devbox/exec",
    kind: "execute",
    status: "in_progress",
    rawInput: {
      box: "arch-dev",
      code: "await sh('systemctl --user reload mekugi-connector');",
    },
  });
  state = applyAcpPermissionRequest(state, {
    requestId: "perm-reload-1",
    agentId: "agy",
    sessionId: "sess-agy-02",
    params: {
      sessionId: "sess-agy-02",
      toolCall: {
        toolCallId: "tc-exec-2",
        title: "mekugi-devbox/exec",
        kind: "execute",
        rawInput: {
          code: "await sh('systemctl --user reload mekugi-connector');",
        },
      },
      options: [
        { optionId: "allow_once", name: "Allow once", kind: "allow_once" },
        { optionId: "allow_always", name: "Allow always", kind: "allow_always" },
        { optionId: "reject_once", name: "Reject", kind: "reject_once" },
      ],
    },
  });
  return state;
}

const meta = {
  title: "Conversation/AcpThread",
  component: AcpThreadFixture,
  parameters: { layout: "fullscreen" },
} satisfies Meta<typeof AcpThreadFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

const geminiReply = `Test one memory stick at a time in slots **A2** and **B2**.
<ElicitationsGroup message="What did you find?">
  <Elicitation label="Freezes in every slot" query="Memtest86+ freezes in A2 and B2. Could the motherboard or CPU be at fault?"/>
  <Elicitation label="Only one stick fails" query="Only one stick fails"/>
</ElicitationsGroup>`;

export const GeminiFollowUps: Story = {
  args: {
    onsend: fn(),
    fixture: {
      agentLabel: "Gemini",
      agentKind: "gemini",
      title: "Investigate memory errors",
      projection: {
        ...createAcpProjectionState(),
        items: snapshotItemsToProjectedItems([
          { kind: "user", id: "user", text: "How do I isolate the faulty DIMM?" },
          { kind: "assistant", id: "reply", text: geminiReply },
        ]),
      },
    },
  },
  async play({ canvas, userEvent, args }) {
    await expect(canvas.queryByText(/ElicitationsGroup/)).not.toBeInTheDocument();
    await expect(canvas.queryByText(/Memtest86/)).not.toBeInTheDocument();
    await userEvent.click(canvas.getByRole("button", { name: "Freezes in every slot" }));
    const query = canvas.getByText(/Memtest86/).textContent!;
    const edit = canvas.getByRole("button", { name: "Edit" });
    const idle = getComputedStyle(edit).backgroundColor;
    await userEvent.tab();
    await userEvent.tab();
    await expect(edit).toHaveFocus();
    await expect(getComputedStyle(edit).outlineStyle).toBe("none");
    await waitFor(() => expect(getComputedStyle(edit).backgroundColor).not.toBe(idle));
    await userEvent.click(edit);
    const field = canvas.getByRole("textbox");
    await expect(field).toHaveFocus();
    await expect(field).toHaveTextContent(query);
    await expect(canvas.queryByRole("button", { name: "Edit" })).not.toBeInTheDocument();
    await userEvent.keyboard("{Shift>}");
    await userEvent.click(canvas.getByRole("button", { name: "Only one stick fails" }));
    await expect(field).toHaveFocus();
    await expect(field.innerText).toBe(`${query}\nOnly one stick fails`);
    await userEvent.click(canvas.getByRole("button", { name: "Freezes in every slot" }));
    await userEvent.keyboard("{/Shift}");
    await expect(field).toHaveFocus();
    await expect(field.innerText).toBe(`${query}\nOnly one stick fails\n${query}`);
    await userEvent.click(canvas.getByRole("button", { name: "Freezes in every slot" }));
    const group = canvas.getByRole("group", { name: "Follow-up actions" });
    await expect(args.onsend).not.toHaveBeenCalled();
    await userEvent.click(within(group.parentElement!).getByRole("button", { name: "Send" }));
    await expect(args.onsend).toHaveBeenCalledExactlyOnceWith(
      "Memtest86+ freezes in A2 and B2. Could the motherboard or CPU be at fault?",
    );
  },
};

export const GeminiFollowUpPreview: Story = {
  args: { ...GeminiFollowUps.args!, preview: true },
  async play({ canvas }) {
    await expect(canvas.getByText(/Memtest86/)).toBeVisible();
  },
};

export const RunnerQuestion: Story = {
  args: {
    fixture: {
      agentLabel: "Antigravity",
      agentKind: "agy",
      title: "Pick the release runner",
      projection: {
        ...createAcpProjectionState(),
        items: snapshotItemsToProjectedItems([
          { kind: "user", id: "user", text: "Can we ship within eight minutes?" },
          {
            kind: "tool",
            id: "comparison",
            title: "MCP Tool exec",
            status: "completed",
            rawOutput: { text: '{"ids":["q42"]}' },
            mekugiItems: [
              {
                type: "agentMessage",
                delivery: "async",
                id: "ask",
                text: "```mekugi-view\n" + JSON.stringify(schedule.view) + "\n```",
                moderation: null,
                phase: null,
                memoryCitation: null,
                questions: [
                  {
                    id: "q42",
                    header: "Release",
                    question: "Which runner should I start?",
                    options: [
                      { label: "Standard", description: "2 CPUs" },
                      {
                        label: "Parallel",
                        description: "8 CPUs",
                        recommended: true,
                        preview: {
                          kind: "figure",
                          figure: JSON.stringify({
                            version: 1,
                            type: "ui",
                            nodes: [{ kind: "Metric", props: { label: "Total", value: "7 min" } }],
                          }),
                        },
                      },
                    ],
                  },
                ],
              },
            ],
          },
        ]),
      },
    },
  },
  async play({ canvas, canvasElement, userEvent }) {
    const group = canvas.getByRole("group", { name: "Release" });
    const prompt = within(group);
    const composer = canvasElement.querySelector('[data-slot="prompt-input"]')!;
    const bounds = composer.getBoundingClientRect();
    const field = group.getBoundingClientRect();
    await expect(field.left).toBeCloseTo(bounds.left, 0);
    await expect(field.right).toBeCloseTo(bounds.right, 0);
    await expect(prompt.getByText("Which runner should I start?")).toBeVisible();
    await userEvent.click(canvas.getByRole("button", { name: "Use Parallel" }));
    await expect(canvas.getByText(/Ready · 7 min/, { selector: "span" })).toBeVisible();
    await expect(prompt.getByRole("radio", { name: /Parallel/ })).toBeChecked();
    await expect(
      within(prompt.getByRole("region", { name: "Option preview" })).getByText("7 min"),
    ).toBeVisible();
    await expect(canvas.queryByText(/mekugi-view|q42/)).not.toBeInTheDocument();
  },
};

export const IdleWithCodeModeAndFigure: Story = {
  args: {
    fixture: {
      agentLabel: "Antigravity",
      agentKind: "agy",
      title: "ACP bridge latency audit",
      cwd: "/home/yusing/projects/mekugi",
      activeTurn: false,
      projection: buildIdleProjection(),
      figures: {
        acp_lat_01: { status: "ready", raw: sampleFigureJson },
      },
    },
  },
  async play({ canvas, userEvent }) {
    await expect(canvas.getByText("I found the latency report.")).toBeVisible();
    await expect(canvas.queryByText(/follow_up_actions|Open report/)).toBeNull();
    const command = canvas.getByText(/go test .*acpbridge/);
    const output = canvas.getByRole("button", { name: "Output: 1 line" });
    await userEvent.click(command);
    await expect(output).toHaveAttribute("aria-expanded", "true");
    await expect(canvas.getByText(/github.com.*acpbridge/)).toBeVisible();
    await userEvent.click(command);
    await expect(output).toHaveAttribute("aria-expanded", "false");
    const source = canvas.getByRole("button", { name: /^Source:/ });
    const file = canvas.getByText(/bridge\.go$/);
    await userEvent.click(file);
    await expect(source).toHaveAttribute("aria-expanded", "true");
    await expect(canvas.getAllByText(/bridge\.go$/)).toHaveLength(1);
    await userEvent.click(canvas.getByText(/bridge\.go$/));
    await expect(source).toHaveAttribute("aria-expanded", "false");
    await expect(canvas.getByRole("img", { name: "Attached image 1" })).toBeVisible();
    await expect(canvas.getByText("ACP Bridge Latency by Operation")).toBeVisible();
    await expect(
      canvas.getByRole("button", { name: /Model settings: Gemini 4 Carbon/ }),
    ).toBeVisible();
    await expect(canvas.getByRole("button", { name: /Context usage: 2%/ })).toBeVisible();
  },
};

export const GeminiReopenedDevboxAndFigure: Story = {
  tags: ["webui-only"],
  args: {
    agentId: "gemini",
    sessionId: "c_gemini_steps",
    fixture: {
      agentKind: "gemini",
      agentLabel: "Gemini",
      sessionCapabilities: { close: {}, setTitle: {} },
      title: "Bridge latency",
      cwd: "/home/yusing/projects/mekugi",
      activeTurn: false,
      projection: {
        ...createAcpProjectionState(),
        items: snapshotItemsToProjectedItems([
          { kind: "user", id: "prompt", text: "Check the bridge and chart the latency." },
          {
            kind: "tool",
            id: "inspect",
            title: "Mekugi Devbox: exec",
            toolKind: "execute",
            status: "completed",
            rawInput: {
              ServerName: "Mekugi Devbox",
              ToolName: "exec",
              Arguments: {
                code: [
                  "const cmd = String.raw`echo '=== figures.go ==='",
                  "cat internal/acpbridge/figures.go",
                  "printf '\\n=== provider.ts ===\\n'",
                  "head -n 80 internal/acpbridge/gemini/provider.ts",
                  "echo '=== key symbols ==='",
                  'rg -n "^func |^type " internal/acpbridge/runtime.go`;',
                  "text(await tools.exec_command({ cmd }));",
                ].join("\n"),
              },
            },
            rawOutput: {
              text: "Wall time: 0.032 seconds\nScript completed\nOutput:\n=== figures.go ===\npackage acpbridge",
            },
          },
          {
            kind: "tool",
            id: "wait",
            title: "Mekugi Devbox: wait",
            toolKind: "execute",
            status: "completed",
            rawInput: { ServerName: "Mekugi Devbox", ToolName: "wait", Arguments: {} },
          },
          {
            kind: "tool",
            id: "poll",
            title: "Mekugi Devbox: exec",
            toolKind: "execute",
            status: "completed",
            rawInput: {
              ServerName: "Mekugi Devbox",
              ToolName: "exec",
              Arguments: {
                code: "// mekugi-chat:0123456789abcdef01234567\nawait tools.wait_command({ session_ids: [42] });",
              },
            },
          },
          {
            kind: "tool",
            id: "missing",
            title: "Mekugi Devbox: exec",
            toolKind: "execute",
            status: "completed",
            rawInput: { ServerName: "Mekugi Devbox", ToolName: "exec", Arguments: {} },
          },
          {
            kind: "tool",
            id: "test",
            title: "Mekugi Devbox: exec",
            toolKind: "execute",
            status: "completed",
            rawInput: {
              ServerName: "Mekugi Devbox",
              ToolName: "exec",
              Arguments: {
                code: "text(await tools.exec_command({ cmd: 'go test ./internal/acpbridge' }));",
              },
            },
            rawOutput: { text: "Wall time: 0.145 seconds\nScript completed\nOutput:\nok" },
          },
          {
            kind: "assistant",
            id: "reply",
            text: "[Figure: Bridge (ACP)](https://www.google.com/search?q=mekugi:figure/acp_lat_01)\n\nThe exec cell took 85 ms.",
          },
        ]),
      },
      figures: { acp_lat_01: { status: "ready", raw: sampleFigureJson } },
    },
  },
  async play({ canvas, canvasElement, userEvent }) {
    await expect(canvas.getByText("Wait", { selector: ":not(.sr-only)" })).toBeVisible();
    await expect(canvasElement).toHaveTextContent("tools.wait_command");
    await expect(canvasElement).not.toHaveTextContent("mekugi-chat:");
    await expect(canvas.getByText(/Command unavailable/)).toBeVisible();
    const inspection = canvas.getByText(/2 read steps · 1 search step/);
    await userEvent.click(inspection);
    await expect(canvasElement).toHaveTextContent("figures.go");
    await expect(canvasElement).toHaveTextContent("provider.ts");
    await expect(canvasElement).not.toHaveTextContent("=== figures.go ===");
    await expect(canvasElement).toHaveTextContent("go test ./internal/acpbridge");
    await expect(canvas.getByText("ACP Bridge Latency by Operation")).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Dictate" })).toBeVisible();
  },
};

export const GeminiActions: Story = {
  tags: ["webui-only"],
  args: { ...GeminiReopenedDevboxAndFigure.args, actions: true },
  async play() {
    const body = within(document.body);
    for (const name of ["Pin", "Rename", "Archive", "Delete"])
      await expect(await body.findByRole("menuitem", { name })).not.toHaveAttribute(
        "aria-disabled",
        "true",
      );
    await expect(body.queryByRole("menuitem", { name: "Fork" })).toBeNull();
    const hint = body.getByText(/Threads keep running on the execution machine/);
    if (hint.getClientRects().length) {
      await expect(hint.getBoundingClientRect().bottom).toBeLessThanOrEqual(window.innerHeight);
    }
  },
};

export const AgyActions: Story = {
  tags: ["webui-only"],
  args: {
    actions: true,
    fixture: {
      ...IdleWithCodeModeAndFigure.args!.fixture!,
      sessionCapabilities: { close: {}, fork: {} },
    },
  },
  async play({ userEvent }) {
    const body = within(document.body);
    for (const name of ["Pin", "Rename", "Fork", "Archive", "Close"])
      await expect(await body.findByRole("menuitem", { name })).not.toHaveAttribute(
        "aria-disabled",
        "true",
      );
    await userEvent.click(body.getByRole("menuitem", { name: "Close" }));
    const notifications = within(body.getByRole("region", { name: "Notifications" }));
    const toast = await notifications.findByRole("status");
    await expect(toast).toHaveTextContent("Thread closed");
    await userEvent.click(within(toast).getByRole("button", { name: "Undo" }));
    await expect(notifications.queryByRole("status")).toBeNull();
  },
};

export const ActiveWithPendingPermission: Story = {
  args: {
    sessionId: "sess-agy-02",
    fixture: {
      agentLabel: "Antigravity",
      agentKind: "agy",
      title: "Reload connector on arch-dev",
      cwd: "/home/yusing/projects/mekugi",
      activeTurn: true,
      activeTurnId: "acp-turn-1",
      turnStartedAt: Date.now() - 8000,
      lastActivityAt: Date.now() - 1000,
      projection: buildActiveWithPermissionProjection(),
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Allow once" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Allow always" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Reject" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Interrupt turn" })).toBeVisible();
  },
};

function buildGeminiLiveProjection() {
  let state = createAcpProjectionState();
  state = appendAcpUserMessage(
    state,
    "Run the integration suite on arch-dev and check subagent status.",
  );
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_thought_chunk",
    content: {
      type: "text",
      text: "Running the Go test suite via Mekugi Devbox Code Mode while a subagent audits Storybook coverage.",
    },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "gem-exec-1",
    title: "MCP Tool exec",
    kind: "execute",
    status: "in_progress",
    rawInput: {
      ServerName: "mekugi-mcp",
      ToolName: "exec",
      Arguments: {
        box: "arch-dev",
        code: "text(await tools.exec_command({ cmd: 'go test -race ./internal/acpbridge/...' }));",
      },
    },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "gem-sub-1",
    title: "MCP Tool invoke_subagent",
    kind: "other",
    status: "in_progress",
    rawInput: {
      ServerName: "mekugi-mcp",
      ToolName: "invoke_subagent",
      Arguments: {
        role: "Storybook Auditor",
        description: "Verify Gemini icons across all Storybook stories",
      },
    },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "config_option_update",
    configOptions: [
      {
        id: "model",
        name: "Model",
        category: "model",
        currentValue: "2",
        options: [
          { value: "1", name: "Gemini 3 Flash" },
          { value: "2", name: "Gemini 3 Pro" },
        ],
      },
    ],
  });
  return state;
}

export const GeminiLiveTurnWithQueue: Story = {
  tags: ["webui-only"],
  args: {
    agentId: "gemini",
    sessionId: "c_gemini_live_01",
    fixture: {
      agentLabel: "Gemini",
      agentKind: "gemini",
      title: "Verify Gemini ACP runtime",
      cwd: "/home/yusing/projects/mekugi",
      activeTurn: true,
      activeTurnId: "acp-turn-gem-1",
      turnStartedAt: Date.now() - 12000,
      lastActivityAt: Date.now() - 500,
      latestDelivery: { itemId: "acp-turn-gem-1", state: "read" },
      projection: buildGeminiLiveProjection(),
      processes: [
        {
          processId: "arch-dev:cell-42",
          mcpSessionId: "arch-dev",
          command: "go test -race ./internal/acpbridge/...",
          stoppable: true,
        },
      ],
      queued: [
        {
          id: "acp-q-1",
          text: "Also rebuild the preview server once tests pass.",
          images: [],
          textAttachments: [],
          prompt: [],
          createdAt: Date.now() - 2000,
        },
      ],
    },
  },
  async play({ canvas, canvasElement }) {
    await expect(canvas.getByText("Active processes")).toBeVisible();
    await expect(canvas.getByText("Queued (1)")).toBeVisible();
    await expect(
      canvas.getByText("Also rebuild the preview server once tests pass."),
    ).toBeVisible();
    await expect(
      canvas.getByRole("button", { name: /Model settings: Gemini 3 Pro/ }),
    ).toBeVisible();
    await expect(canvasElement.querySelector('svg[data-brand="gemini"]')).not.toBeNull();
  },
};

function buildStopHookBlockProjection() {
  let state = createAcpProjectionState();
  state = appendAcpUserMessage(state, "Propose how to handle out-of-workspace file links.");
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    messageId: "step-72",
    content: {
      type: "text",
      text:
        "Recommendation: lift workspace confinement on human file preview links while keeping size and UTF-8 checks.\n" +
        "<follow_up_actions><action>Implement Option 1</action><action>Keep Check workspace-scoped</action></follow_up_actions>",
    },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "hook",
    itemId: "hook-step-73",
    hook: {
      event: "stop",
      status: "blocked",
      text: "Notice: 'main' has landed 2 new commits while you were working. Consider rebasing if changes overlap.",
      observedAt: Date.now() - 12_000,
    },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-git-log",
    title: "git log --oneline -n 2",
    kind: "execute",
    status: "completed",
    rawOutput:
      "55c881f2 chore(mise): lock linux review tools\neb12ab90 feat(setup): run linux review tools",
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    messageId: "step-74",
    content: {
      type: "text",
      text: "No local edits were made for this proposal, so the commits on main do not affect it.",
    },
  });
  return finalizeAcpStreaming(state);
}

export const StopHookBlockKeepsActions: Story = {
  args: {
    fixture: {
      agentLabel: "Antigravity",
      agentKind: "agy",
      title: "Out-of-workspace file preview proposal",
      cwd: "/home/yusing/projects/mekugi",
      activeTurn: false,
      projection: buildStopHookBlockProjection(),
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText(/Recommendation: lift workspace confinement/)).toBeVisible();
    await expect(canvas.getByText("blocked")).toBeVisible();
    await expect(
      canvas.getByText(/Notice: 'main' has landed 2 new commits while you were working/),
    ).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Implement Option 1" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Keep Check workspace-scoped" })).toBeVisible();
    await expect(canvas.queryByText(/follow_up_actions/)).toBeNull();
  },
};
