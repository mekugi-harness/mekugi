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
