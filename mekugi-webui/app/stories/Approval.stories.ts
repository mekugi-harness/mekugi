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

function expectTone(button: HTMLElement, token: string) {
  const style = getComputedStyle(button);
  const expected = style.getPropertyValue(token).trim();
  expect(CSS.supports("color", expected)).toBe(true);
  const swatch = document.createElement("span");
  swatch.style.color = expected;
  document.body.append(swatch);
  const swatchColor = getComputedStyle(swatch).color;
  swatch.remove();
  expect(style.color).toBe(swatchColor);
}

export const Decisions: Story = {
  async play({ canvas }) {
    const once = canvas.getByRole("button", { name: "Allow once" });
    const session = canvas.getByRole("button", { name: "Allow for this session" });
    const deny = canvas.getByRole("button", { name: "Deny" });
    for (const button of [once, session, deny]) await expect(button).toBeVisible();
    const colors = [once, session, deny].map((button) => getComputedStyle(button).backgroundColor);
    expect(new Set(colors).size).toBe(3);
    expect(colors).not.toContain("rgba(0, 0, 0, 0)");
    expectTone(once, "--pill-warning-ink");
    expectTone(session, "--destructive");
    expectTone(deny, "--live-ink");
    await userEvent.tab();
    await expect(once).toHaveFocus();
    await userEvent.tab();
    await expect(session).toHaveFocus();
    await userEvent.tab();
    await expect(deny).toHaveFocus();
    await userEvent.keyboard("{Enter}");
    await expect(
      canvas.getByRole("textbox", { name: "Reason for denial (optional)" }),
    ).toBeVisible();
    expectTone(canvas.getByRole("button", { name: "Deny" }), "--live-ink");
    await userEvent.click(canvas.getByRole("button", { name: "Cancel" }));
    await expect(canvas.getByRole("button", { name: "Allow once" })).toBeVisible();
  },
};

const password: Approval = {
  ...approval,
  method: "shellGuard/requestSecret",
  request: {
    id: 1,
    method: "shellGuard/requestSecret",
    params: {
      threadId: approval.threadId,
      turnId: "turn",
      startedAtMs: 0,
      kind: "sudoPassword",
      executable: "/usr/bin/sudo",
      argv: ["sudo", "id"],
      cwd: "/workspace",
    },
  },
  canProvide: true,
  title: "Sudo password",
  subject: "/usr/bin/sudo id",
  details: ["Directory: /workspace"],
  choices: [],
};

export const Password: Story = { args: { item: password } };
export const Passphrase: Story = {
  args: {
    item: {
      ...password,
      title: "GPG passphrase",
      subject: "/usr/bin/gpg",
      request: {
        ...password.request,
        params: {
          ...password.request.params,
          kind: "gpgPassphrase",
          executable: "/usr/bin/gpg",
          argv: ["/usr/bin/gpg"],
        },
      },
    },
  },
};
export const TerminalRequired: Story = { args: { item: { ...password, canProvide: false } } };
