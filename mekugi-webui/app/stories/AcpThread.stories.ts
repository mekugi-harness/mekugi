import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import {
  appendAcpUserMessage,
  applyAcpPermissionRequest,
  applyAcpSessionUpdate,
  createAcpProjectionState,
  finalizeAcpStreaming,
} from "../src/lib/acp-projection";
import type { AcpAgentInfo } from "../src/lib/acp-transport";
import AcpThreadFixture from "./AcpThreadFixture.svelte";

const agyAgent: AcpAgentInfo = {
  id: "agy",
  label: "Antigravity",
  kind: "agy",
  ready: true,
  defaultCwd: "/home/yusing/projects/mekugi",
  agentInfo: { name: "agy", version: "1.6.1" },
  agentCapabilities: {
    loadSession: true,
    promptCapabilities: { image: true },
  },
};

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

function buildIdleProjection() {
  let state = createAcpProjectionState();
  state = appendAcpUserMessage(
    state,
    "Inspect the ACP bridge tests and chart the latency breakdown.",
  );
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "agent_thought_chunk",
    content: {
      type: "text",
      text: "I will run the focused package test suite through Code Mode and summarize the timings in a figure.",
    },
  });
  state = applyAcpSessionUpdate(state, {
    sessionUpdate: "tool_call",
    toolCallId: "tc-exec-1",
    title: "mekugi-devbox/exec",
    kind: "execute",
    status: "completed",
    rawInput: {
      box: "arch-dev",
      workdir: "/home/yusing/projects/mekugi",
      code: "const out = await sh('go test ./apps/mekugi/internal/acpbridge/...');\nconsole.log(out.stdout);",
    },
    rawOutput: {
      stdout: "ok  github.com/mekugi-harness/mekugi/apps/mekugi/internal/acpbridge  0.145s",
      exitCode: 0,
    },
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
        currentValue: "gemini-3-pro",
        options: [
          { value: "gemini-3-pro", name: "Gemini 3 Pro" },
          { value: "gemini-3-flash", name: "Gemini 3 Flash" },
        ],
      },
    ],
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

export const IdleWithCodeModeAndFigure: Story = {
  args: {
    fixture: {
      agent: agyAgent,
      title: "ACP bridge latency audit",
      cwd: "/home/yusing/projects/mekugi",
      activeTurn: false,
      turnUsage: {
        inputTokens: 14200,
        outputTokens: 1850,
        cachedInputTokens: 9600,
        costUsd: 0.04,
        durationMs: 4200,
      },
      projection: buildIdleProjection(),
      figures: {
        acp_lat_01: { status: "ready", raw: sampleFigureJson },
      },
      onsend: fn(),
      onconfig: fn(),
    },
  },
  async play({ canvas }) {
    await expect(
      canvas.getByRole("group", { name: "ACP Bridge Latency by Operation" }),
    ).toBeVisible();
    await expect(canvas.getByText("Exec")).toBeVisible();
  },
};

export const ActiveWithPendingPermission: Story = {
  args: {
    sessionId: "sess-agy-02",
    fixture: {
      agent: agyAgent,
      title: "Reload connector on arch-dev",
      cwd: "/home/yusing/projects/mekugi",
      activeTurn: true,
      projection: buildActiveWithPermissionProjection(),
      onrespond: fn(),
      oncancel: fn(),
      onsend: fn(),
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Allow once" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Allow always" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Reject" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Stop turn" })).toBeVisible();
  },
};
