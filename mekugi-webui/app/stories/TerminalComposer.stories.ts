import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import ShellComposerComparison from "./ShellComposerComparison.svelte";

const meta = {
  title: "Terminal/Native palette",
  component: ShellComposerComparison,
  args: { state: "shell", terminalOnly: true, theme: "terminal" },
  argTypes: {
    state: { control: "select", options: ["shell", "normal", "empty"] },
    theme: { table: { disable: true } },
    terminalOnly: { table: { disable: true } },
  },
  tags: ["tui-only"],
} satisfies Meta<typeof ShellComposerComparison>;
export default meta;

export const ShellComposer: StoryObj<typeof meta> = {
  async play({ canvas }) {
    await expect(canvas.queryByRole("region", { name: "WebUI" })).not.toBeInTheDocument();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "! printf",
    );
  },
};
