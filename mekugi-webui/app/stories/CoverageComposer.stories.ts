import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, waitFor } from "storybook/test";
import CoverageComposerFixture from "./CoverageComposerFixture.svelte";

const meta = {
  title: "Coverage/Thread composer",
  component: CoverageComposerFixture,
  args: { draft: "Keep the reconnect list visible." },
  argTypes: {
    mode: {
      control: "select",
      options: ["ready", "working", "offline", "delegate", "one-off", "hook-review"],
    },
  },
} satisfies Meta<typeof CoverageComposerFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const WorkingSteering: Story = {
  args: { mode: "working" },
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Interrupt turn" })).toBeEnabled();
    await waitFor(() => expect(canvas.getByRole("button", { name: "Steer turn" })).toBeEnabled());
  },
};
export const OfflineRetainsDraft: Story = {
  args: { mode: "offline" },
  async play({ canvas }) {
    await expect(canvas.getByRole("textbox")).toHaveValue("Keep the reconnect list visible.");
    await expect(canvas.getByRole("button", { name: "Send message" })).toBeDisabled();
  },
};
export const AttachedFile: Story = {
  args: { attachedFile: true },
  async play({ canvas }) {
    await expect(canvas.getByRole("list", { name: "Attachments" })).toHaveTextContent(
      "reconnect.md",
    );
    await expect(canvas.getByRole("button", { name: /Remove.*reconnect.md/ })).toBeVisible();
  },
};
export const SlashCompletions: Story = {
  args: { draft: "/" },
  async play({ canvas }) {
    await expect(canvas.getByText("/rewind", { exact: true })).toBeVisible();
  },
};
export const PathCompletions: Story = {
  args: { draft: "@reconnect" },
  async play({ canvas }) {
    await expect(await canvas.findByText("docs/reconnect.md", { exact: false })).toBeVisible();
  },
};
export const SkillCompletions: Story = {
  args: { draft: "$com" },
  async play({ canvas }) {
    await expect(await canvas.findByText("$commit", { exact: true })).toBeVisible();
  },
};
export const DelegateTarget: Story = {
  args: { mode: "delegate" },
  async play({ canvas }) {
    await expect(canvas.getByText("Reviewer", { exact: true })).toBeVisible();
  },
};
export const OneOffTarget: Story = {
  args: { mode: "one-off" },
  async play({ canvas }) {
    await expect(canvas.getByRole("textbox")).toHaveAttribute(
      "placeholder",
      expect.stringContaining("One-off"),
    );
  },
};

export const AwaitingHookReview: Story = {
  args: { mode: "hook-review" },
  async play({ canvas }) {
    await expect(canvas.getByRole("textbox")).toHaveValue("Keep the reconnect list visible.");
    await expect(canvas.getByRole("button", { name: "Send message" })).toBeDisabled();
  },
};
