import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import Transcript from "../src/lib/Transcript.svelte";

const prompt = {
  position: 1,
  seq: 1,
  turn: 1,
  text: "Keep the thread list visible when the connection drops.",
};
const reply = {
  position: 2,
  seq: 2,
  kind: "final",
  text: "The sidebar now keeps the **last known threads** visible while the machine reconnects.\n\n- The current selection stays highlighted.\n- Offline threads can’t be opened until the connection returns.",
};
const meta = {
  title: "Conversation/Transcript",
  component: Transcript,
  args: { entries: [prompt, reply], onselect: fn() },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Empty: Story = { args: { entries: [] } };
export const Exchange: Story = {
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Copy response" })).toBeVisible();
    await expect(canvas.queryByRole("button", { name: "Details" })).not.toBeInTheDocument();
  },
};
export const WithDetails: Story = {
  args: { entries: [prompt, { ...reply, values: [{ detailsAvailable: {} }] }] },
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Details" })).toBeVisible();
  },
};
export const CodeBlock: Story = {
  args: {
    entries: [
      prompt,
      {
        ...reply,
        text: "Keep the last successful list:\n\n```ts\nconst visible = current ?? previous;\n```",
      },
    ],
  },
};
export const Streaming: Story = {
  args: {
    entries: [
      prompt,
      {
        ...reply,
        kind: "assistant",
        running: true,
        text: "The last successful list stays visible while",
      },
    ],
  },
};

export const InlineFigure: Story = {
  args: {
    entries: [
      {
        position: 1,
        seq: 1,
        turn: 1,
        text: "Compare CI build durations across our supported targets.",
      },
      {
        position: 2,
        seq: 2,
        kind: "assistant",
        text: "Here are the latest median build durations on `main`:",
      },
      {
        position: 3,
        seq: 3,
        kind: "figure",
        text: JSON.stringify({
          version: 1,
          type: "bar",
          title: "Build Duration by Target",
          unit: "s",
          note: "Median across the last 10 runs on main.",
          items: [
            { label: "linux-x64", value: 42 },
            { label: "macos-arm64", value: 58 },
            { label: "windows-x64", value: 91 },
          ],
        }),
      },
      {
        position: 4,
        seq: 4,
        kind: "figure",
        text: JSON.stringify({
          version: 1,
          type: "table",
          title: "CI Build Matrix",
          unit: "s",
          columns: ["Target", "Build", "Test", "Cache Hit"],
          rows: [
            ["linux-x64", 42, 18, true],
            ["macos-arm64", 58, 24, true],
            ["windows-x64", 91, 37, false],
          ],
        }),
      },
      {
        position: 5,
        seq: 5,
        kind: "final",
        text: "Windows remains the slowest target because its runner has a cold cache.",
      },
    ],
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("img", { name: "Build Duration by Target" })).toBeVisible();
    await expect(canvas.getByText("CI Build Matrix")).toBeVisible();
  },
};
