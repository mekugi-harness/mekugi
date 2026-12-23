import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, waitFor, within } from "storybook/test";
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
    await expect(canvas.getByRole("textbox")).toHaveTextContent("Keep the reconnect list visible.");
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
      "aria-placeholder",
      expect.stringContaining("One-off"),
    );
  },
};

export const AwaitingHookReview: Story = {
  args: { mode: "hook-review" },
  async play({ canvas }) {
    await expect(canvas.getByRole("textbox")).toHaveTextContent("Keep the reconnect list visible.");
    await expect(canvas.getByRole("button", { name: "Send message" })).toBeDisabled();
  },
};

export const EditQueuedMessage: Story = {
  args: { mode: "working", draft: "", waiting: true },
  async play({ canvas, userEvent }) {
    const edit = await canvas.findByRole("button", { name: "Edit queued message 2" });
    await waitFor(() => expect(edit).toBeEnabled());
    await userEvent.click(edit);
    const field = canvas.getByRole("textbox");
    await waitFor(() => expect(field).toHaveTextContent("Second follow-up"));
    await expect(field).toHaveFocus();
    await expect(canvas.getByText("First follow-up")).toBeVisible();
  },
};

export const OverwriteDraft: Story = {
  args: { mode: "working", draft: "Unsent", waiting: true },
  async play({ canvas, canvasElement, userEvent }) {
    const page = within(canvasElement.ownerDocument.body);
    const edit = await canvas.findByRole("button", { name: "Edit queued message 2" });
    await waitFor(() => expect(edit).toBeEnabled());
    await userEvent.click(edit);
    await userEvent.click(await page.findByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(canvas.getByRole("textbox")).toHaveTextContent("Unsent"));
    await expect(canvas.getByText("Second follow-up")).toBeVisible();
    await userEvent.click(edit);
    await userEvent.click(await page.findByRole("button", { name: "Replace draft" }));
    await waitFor(() => expect(canvas.getByRole("textbox")).toHaveTextContent("Second follow-up"));
    await expect(canvas.getByText("First follow-up")).toBeVisible();
  },
};

export const QuietTurn: Story = {
  args: { mode: "working", quiet: true },
  async play({ canvas }) {
    await expect(canvas.getByText("Reading src/main.ts")).toBeVisible();
    await expect(canvas.getByText(/No update for 59s/)).toBeVisible();
  },
};
export const Connecting: Story = { args: { connecting: true } };
export const ContextUsage: Story = {
  async play({ canvas, canvasElement }) {
    const ring = canvas.getByRole("button", { name: /Context usage: 38%/ });
    ring.focus();
    await expect(
      await within(canvasElement.ownerDocument.body).findByRole("tooltip"),
    ).toHaveTextContent(/48,000 of 128,000 tokens/);
  },
};
