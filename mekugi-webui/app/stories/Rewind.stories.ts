import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, waitFor, within } from "storybook/test";
import RewindConfirm from "../src/lib/RewindConfirm.svelte";

const taskFiles = {
  changeIds: ["amber2", "amber3"],
  restore: ["codex-example.json"],
  delete: ["codex-example-2.json"],
};
const preview = { changeIds: ["workspace1"], reason: null, taskFiles };

const meta = {
  title: "Conversation/Rewind",
  component: RewindConfirm,
  args: {
    label: "Keep the thread list visible when the connection drops.",
    onapply: fn(),
    oncancel: fn(),
    onclose: fn(),
  },
} satisfies Meta<typeof RewindConfirm>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Checking: Story = {
  async play({ canvasElement }) {
    const dialog = within(canvasElement.ownerDocument.body);
    await expect(await dialog.findByRole("status")).toBeVisible();
    await expect(dialog.queryByRole("button", { name: /Keep/ })).not.toBeInTheDocument();
  },
};
export const NoEdits: Story = {
  args: { preview: { changeIds: [], reason: "No captured workspace edits." } },
};
export const WorkspaceOnly: Story = {
  args: { preview: { changeIds: ["workspace1"], reason: null } },
};
export const TaskFilesOnly: Story = {
  args: { preview: { ...preview, changeIds: [], reason: "No captured workspace edits." } },
};
export const RestoreAndDelete: Story = {
  args: { preview },
  async play({ canvasElement, userEvent, args }) {
    const dialog = within(canvasElement.ownerDocument.body);
    await expect(await dialog.findByText("codex-example-2.json")).toBeVisible();
    await expect(dialog.getByText("Delete")).toBeVisible();
    await expect(dialog.getByText("codex-example.json")).toBeVisible();
    await waitFor(() => expect(dialog.getByRole("button", { name: "Cancel" })).toHaveFocus());
    await userEvent.click(dialog.getByRole("button", { name: "Keep workspace edits" }));
    await expect(args.onapply).toHaveBeenCalledWith({ expectedTaskFiles: taskFiles });
  },
};
export const RevertBoth: Story = {
  args: { preview },
  globals: { viewport: { value: "phone" } },
  async play({ canvasElement, userEvent, args }) {
    const dialog = within(canvasElement.ownerDocument.body);
    await userEvent.click(await dialog.findByRole("button", { name: "Revert workspace edits" }));
    await expect(args.onapply).toHaveBeenCalledWith({
      expectedTaskFiles: taskFiles,
      expectedChangeIds: preview.changeIds,
    });
  },
};
export const ExternalChanges: Story = {
  args: {
    preview: {
      changeIds: [],
      reason: null,
      taskReason: "codex-example.json has changed since it was captured.",
    },
  },
  globals: { viewport: { value: "phone" } },
  async play({ canvasElement, userEvent, args }) {
    const dialog = within(canvasElement.ownerDocument.body);
    await userEvent.click(
      await dialog.findByRole("button", { name: "Rewind without changing task files" }),
    );
    await expect(args.onapply).toHaveBeenCalledWith({ leaveTaskFilesAlone: true });
    await expect(dialog.queryByRole("button", { name: /Keep/ })).not.toBeInTheDocument();
  },
};
export const MissingHistory: Story = {
  args: { preview: { changeIds: [], reason: null, taskReason: "Task history is incomplete." } },
};
export const Busy: Story = { args: { preview, busy: true } };
export const Applying: Story = { args: { preview, pending: true } };
export const PreviewFailed: Story = {
  args: { failure: "Could not preview changes. Check your connection." },
};
export const PartialFailure: Story = {
  args: { preview, failure: "Task files were restored, but thread history could not be replaced." },
  async play({ canvasElement, userEvent, args }) {
    const dialog = within(canvasElement.ownerDocument.body);
    await userEvent.click(await dialog.findByRole("button", { name: "Cancel" }));
    await expect(args.oncancel).toHaveBeenCalledOnce();
    await expect(dialog.queryByRole("button", { name: /Keep|Revert/ })).not.toBeInTheDocument();
  },
};
