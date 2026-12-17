import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, userEvent } from "storybook/test";
import Prompt from "../src/lib/Prompt.svelte";
import type { Approval } from "../src/lib/protocol";

const approval: Approval = {
  id: "approval-story",
  requestId: 1,
  method: "shellGuard/requestApproval",
  threadId: "approval-story",
  title: "Approve shell command",
  subject: "git status --short",
  details: ["Read the working-tree status before summarizing changes."],
  choices: [
    { id: 0, label: "Allow once", decision: "accept" },
    { id: 1, label: "Allow for this session", decision: "acceptForSession" },
    { id: 2, label: "Deny", decision: "decline", deny: true },
  ],
};

const meta = {
  title: "Conversation/Shell approval",
  component: Prompt,
  args: { item: approval },
  parameters: { layout: "padded" },
} satisfies Meta<typeof Prompt>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Decisions: Story = {
  async play({ canvas }) {
    const once = canvas.getByRole("button", { name: "Allow once" });
    const session = canvas.getByRole("button", { name: "Allow for this session" });
    const deny = canvas.getByRole("button", { name: "Deny" });
    for (const button of [once, session, deny]) await expect(button).toBeVisible();
    const colors = [once, session, deny].map((button) => getComputedStyle(button).backgroundColor);
    expect(new Set(colors).size).toBe(3);
    expect(colors).not.toContain("rgba(0, 0, 0, 0)");
    await userEvent.tab();
    await expect(once).toHaveFocus();
    await userEvent.tab();
    await expect(session).toHaveFocus();
    await userEvent.tab();
    await expect(deny).toHaveFocus();
  },
};
