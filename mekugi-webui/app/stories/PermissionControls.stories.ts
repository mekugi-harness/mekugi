import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, waitFor, within } from "storybook/test";
import PermissionControls from "../src/lib/PermissionControls.svelte";

const meta = {
  title: "Conversation/Permissions",
  component: PermissionControls,
  parameters: { layout: "centered" },
  args: {
    profile: ":workspace",
    profiles: [
      { id: ":read-only", label: "Read only", description: null, allowed: true },
      { id: ":workspace", label: "Workspace", description: null, allowed: true },
      { id: ":danger-full-access", label: "Full access", description: null, allowed: true },
      { id: "audit", label: "audit", description: "Team profile", allowed: false },
    ],
    approvalPolicy: "on-request",
    guard: true,
    onchange: fn(),
  },
} satisfies Meta<typeof PermissionControls>;
export default meta;
type Story = StoryObj<typeof meta>;

export const GuardOn: Story = {
  async play({ canvasElement, args, userEvent }) {
    const page = within(canvasElement.ownerDocument.body);
    const toggle = page.getByRole("switch", { name: "Remote write guard" });
    await expect(toggle).toBeChecked();
    await userEvent.click(toggle);
    await expect(args.onchange).toHaveBeenCalledWith({ remoteWriteGuard: false });
    await userEvent.click(page.getByText("Workspace"));
    await expect(await page.findByRole("option", { name: /audit/ })).toHaveAttribute(
      "data-disabled",
    );
    await userEvent.click(page.getByRole("option", { name: /^Read only/ }));
    await expect(args.onchange).toHaveBeenCalledWith({ permissions: ":read-only" });
    await waitFor(() => expect(page.queryByRole("listbox")).toBeNull());
    await userEvent.click(page.getByRole("combobox", { name: "Approval" }));
    await userEvent.click(await page.findByRole("option", { name: /Never/ }));
    await expect(args.onchange).toHaveBeenCalledWith({ approvalPolicy: "never" });
  },
};
export const GuardOff: Story = {
  args: { guard: false, profile: ":danger-full-access", approvalPolicy: "never" },
};
export const FullAccessAutoReview: Story = {
  args: {
    guard: true,
    profile: ":danger-full-access",
    approvalPolicy: "on-request",
    approvalsReviewer: "auto_review",
  },
  async play({ canvasElement }) {
    const page = within(canvasElement.ownerDocument.body);
    await expect(page.getByRole("combobox", { name: "Approval" })).toHaveTextContent("Auto review");
  },
};
export const Unavailable: Story = {
  args: { guard: null, profile: ":read-only", approvalPolicy: "untrusted" },
};
export const Compact: Story = { args: { compact: true } };
