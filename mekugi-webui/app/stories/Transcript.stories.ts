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
