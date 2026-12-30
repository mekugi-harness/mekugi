import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, within } from "storybook/test";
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
    sessionUpdate: "tool_call",
    toolCallId: "latency",
    title: "MCP Tool exec",
    status: "completed",
    mekugiItems: [
      {
        type: "functionCallOutput",
        namespace: "functions",
        name: "figure",
        id: "code-mode-figure:latency",
        output: sampleFigureJson,
      },
    ],
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_message_chunk",
    content: {
      type: "text",
      text: [
        "All `acpbridge` tests pass on `arch-dev`. The chart shows the measured latency breakdown.",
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

export const Compacting: Story = {
  args: {
    sessionId: "compacting",
    fixture: {
      agentLabel: "Antigravity",
      agentKind: "agy",
      title: "Review the release plan",
      cwd: "/workspace",
      activeTurn: true,
      projection: appendAcpUserMessage(
        applyAcpSessionUpdate(appendAcpUserMessage(createAcpProjectionState(), "/usage"), {
          sessionUpdate: "available_commands_update",
          availableCommands: [{ name: "usage", description: "Show token usage" }],
        }),
        "/compact",
      ),
    },
  },
  async play({ canvasElement }) {
    const canvas = within(canvasElement);
    await expect(await canvas.findByText("Compacting context")).toBeVisible();
    await expect(canvas.queryByText("/compact")).toBeNull();
    await expect(canvasElement.querySelector('[data-kind="user"]')).toBeNull();
  },
};

export const ContinueAfterCompaction: Story = {
  args: {
    ...Compacting.args,
    fixture: {
      ...Compacting.args!.fixture!,
      projection: appendAcpUserMessage(Compacting.args!.fixture!.projection, "continue"),
    },
  },
  async play({ canvasElement }) {
    const canvas = within(canvasElement);
    await expect(await canvas.findByText("Context compaction")).toBeVisible();
    await expect(canvas.queryByText("/compact")).toBeNull();
    const messages = canvasElement.querySelectorAll('[data-kind="user"]');
    await expect(messages).toHaveLength(1);
    await expect(messages[0]).toHaveTextContent("continue");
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
