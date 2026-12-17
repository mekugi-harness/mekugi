import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import ShellComposerComparison from "./ShellComposerComparison.svelte";
import sample from "./terminal/shell-dark.json";

const meta: Meta<typeof ShellComposerComparison> = {
  title: "Client comparison/Shell composer",
  component: ShellComposerComparison,
  args: { state: "shell" },
  argTypes: {
    state: { control: "select", options: ["shell", "normal", "empty"] },
    theme: { table: { disable: true } },
    terminalOnly: { table: { disable: true } },
  },
  tags: ["paired"],
  render(args, { globals }) {
    const theme: "dark" | "light" =
      globals.theme === "system"
        ? matchMedia("(prefers-color-scheme: light)").matches
          ? "light"
          : "dark"
        : globals.theme === "light"
          ? "light"
          : "dark";
    return { Component: ShellComposerComparison, props: { ...args, theme } };
  },
};
export default meta;

type Story = StoryObj<typeof ShellComposerComparison>;
export const Shell: Story = {
  args: { state: "shell" },
  async play({ canvas }) {
    await expect(canvas.getByRole("textbox", { name: "Shell command" })).toHaveValue(
      sample.frames.find((frame) => frame.state === "shell")?.draft.slice(1),
    );
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "! printf",
    );
  },
};
export const Normal: Story = {
  args: { state: "normal" },
  async play({ canvas }) {
    await expect(canvas.queryByRole("textbox", { name: "Shell command" })).not.toBeInTheDocument();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "❯ printf",
    );
  },
};
export const Empty: Story = {
  args: { state: "empty" },
  async play({ canvas }) {
    await expect(canvas.getByRole("textbox", { name: "Shell command" })).toHaveValue("");
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent("!");
  },
};
