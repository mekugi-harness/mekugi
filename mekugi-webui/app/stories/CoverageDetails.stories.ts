import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import type { ThreadItem } from "../src/lib/protocol";
import CoverageDetailsFixture from "./CoverageDetailsFixture.svelte";

const command: Extract<ThreadItem, { type: "commandExecution" }> = {
  type: "commandExecution",
  id: "shell",
  command: "git status --short",
  cwd: "/work/mekugi",
  processId: null,
  pluginId: null,
  scriptPath: null,
  source: "agent",
  status: "completed",
  commandActions: [],
  aggregatedOutput: " M docs/reconnect.md",
  exitCode: 0,
  durationMs: 38,
};
const meta = {
  title: "Coverage/Item and file details",
  component: CoverageDetailsFixture,
} satisfies Meta<typeof CoverageDetailsFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const FilePreview: Story = {
  args: { fileState: "ready" },
  async play({ canvas }) {
    await expect(await canvas.findByText(/next \?\? previous/)).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Copy code" })).toBeVisible();
  },
};
export const LoadingFilePreview: Story = {
  args: { fileState: "loading" },
  async play({ canvas }) {
    await expect(await canvas.findByRole("status", { name: "Loading item details" })).toBeVisible();
  },
};
export const UnavailableFile: Story = {
  args: { fileState: "error" },
  async play({ canvas }) {
    await expect(await canvas.findByRole("alert")).toHaveTextContent(
      "Cannot reach this machine's connector",
    );
  },
};
export const CompletedCommand: Story = {
  args: { item: command },
  async play({ canvas }) {
    await expect(await canvas.findByText(/Completed.*exit 0/)).toBeVisible();
    await expect(canvas.getByText(/M docs\/reconnect.md/)).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Copy code" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Copy output" })).toBeVisible();
  },
};
export const FailedCommand: Story = {
  args: {
    item: {
      ...command,
      id: "failed",
      command: "bun test",
      status: "failed",
      aggregatedOutput: "Failed: expected the last known thread to remain visible.",
      exitCode: 1,
    },
  },
  async play({ canvas }) {
    await expect(await canvas.findByText(/Failed.*exit 1/)).toBeVisible();
  },
};
export const RunningCommand: Story = {
  args: {
    item: {
      ...command,
      id: "running",
      command: "bun run dev",
      status: "inProgress",
      exitCode: null,
      durationMs: null,
      aggregatedOutput: "Waiting for clients.",
    },
  },
  async play({ canvas }) {
    await expect(await canvas.findByText(/^Running/)).toBeVisible();
  },
};
export const FileEdit: Story = {
  args: {
    item: {
      type: "fileChange",
      id: "edited",
      status: "completed",
      changes: [
        {
          path: "docs/reconnect.md",
          kind: { type: "update", move_path: null },
          diff: "@@ -1 +1 @@\n-Reset the list.\n+Keep the last known threads.",
        },
      ],
    },
  },
  async play({ canvas }) {
    await expect(await canvas.findByText("docs/reconnect.md")).toBeVisible();
    await expect(canvas.getByText(/Keep the last known threads/)).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Copy code" })).toBeVisible();
  },
};
export const ReasoningSummary: Story = {
  args: {
    item: {
      type: "reasoning",
      id: "reasoning",
      summary: ["Compare the connector’s last known state against the current connection."],
      content: [],
    },
  },
  async play({ canvas }) {
    await expect(await canvas.findByText(/Compare the connector/)).toBeVisible();
  },
};
export const NoPublicSummary: Story = {
  args: { item: { type: "reasoning", id: "no-summary", summary: [], content: [] } },
  async play({ canvas }) {
    await expect(await canvas.findByText("No public summary was provided.")).toBeVisible();
  },
};
export const SourceAttachment: Story = {
  args: {
    item: {
      type: "functionCallOutput",
      id: "source",
      name: "preload",
      namespace: "context",
      output: "Keep the last known threads.",
      sourceReceipts: [
        {
          reference: "docs/reconnect.md",
          diagnostic: null,
          content: { type: "preview", text: "Keep the last known threads.", bytes: 180 },
        },
      ],
    },
  },
  async play({ canvas }) {
    await expect(await canvas.findByText(/Preview · \d+ of 180 bytes/)).toBeVisible();
    await expect(canvas.getByText("docs/reconnect.md")).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Copy code" })).toBeVisible();
  },
};
export const UnavailableAttachment: Story = {
  args: { unavailableAttachment: true },
  async play({ canvas }) {
    await expect(canvas.getByText("Attachment content unavailable.")).toBeVisible();
  },
};
