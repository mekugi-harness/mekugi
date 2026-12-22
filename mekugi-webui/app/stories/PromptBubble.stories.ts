import type { Meta, StoryObj } from "@storybook/svelte-vite";
import PromptBubble from "../src/lib/PromptBubble.svelte";

const entry = { position: 1, seq: 1, turn: 1 };
export default {
  title: "Conversation/Prompt",
  component: PromptBubble,
  parameters: { layout: "padded" },
} satisfies Meta<typeof PromptBubble>;

type Story = StoryObj<typeof PromptBubble>;

export const Short: Story = {
  args: { entry: { ...entry, text: "Keep the thread list visible when the connection drops." } },
};
export const Multiline: Story = {
  args: {
    entry: {
      ...entry,
      text: "Review the changes to `navigation.ts`.\n\nCheck the following:\n- Keyboard access\n- Narrow screens\n- Long project names",
    },
  },
};
const deliveryEntry = { ...entry, text: "Run the test suite and report any failures." };
export const Sending: Story = {
  args: { entry: deliveryEntry, delivery: { state: "sending" } },
};
export const Sent: Story = {
  args: { entry: deliveryEntry, delivery: { state: "sent" } },
};
export const Delivered: Story = {
  args: { entry: deliveryEntry, delivery: { state: "delivered" } },
};
export const Read: Story = {
  args: { entry: deliveryEntry, delivery: { state: "read" } },
};
export const Failed: Story = {
  args: {
    entry: deliveryEntry,
    delivery: { state: "failed", error: "Upstream connection reset while streaming." },
  },
};
