import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, waitFor, within } from "storybook/test";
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

export const FullAccessNoApprovals: Story = {
  args: { fullAccess: true },
  async play({ canvas }) {
    await expect(await canvas.findByText("YOLO")).toBeVisible();
  },
};
export const Sleeping: Story = {
  args: { sleeping: true, draft: "" },
  async play({ canvas }) {
    await expect(canvas.getByText(/Sleeping until/)).toBeVisible();
    await expect(canvas.queryByRole("button", { name: "Interrupt turn" })).toBeNull();
  },
};
export const WorkingSteering: Story = {
  args: { mode: "working" },
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Interrupt turn" })).toBeEnabled();
    await waitFor(() => expect(canvas.getByRole("button", { name: "Steer turn" })).toBeEnabled());
  },
};
export const FailedTurn: Story = {
  args: {
    draft: "",
    status: {
      alert: true,
      text: "Failed",
      completed: 1_672_778,
      failure: "No response after 240s.",
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Failed in 27m 52s: No response after 240s.")).toBeVisible();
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
export const SteerWithVideo: Story = {
  args: { mode: "working", onSteer: fn() },
  async play({ args, canvas, userEvent }) {
    const steer = canvas.getByRole("button", { name: "Steer turn" });
    await waitFor(() => expect(steer).toBeEnabled());
    const name = "IMG_5928 copy.mov";
    const file = new File([new ArrayBuffer(256 * 1024)], name, { type: "video/quicktime" });
    await userEvent.upload(canvas.getByLabelText("Upload files"), file);
    await userEvent.click(steer);
    await waitFor(() =>
      expect(args.onSteer).toHaveBeenCalledWith(
        expect.objectContaining({
          input: [
            expect.objectContaining({ type: "text", text: expect.stringContaining(name) }),
            { type: "file", name, url: expect.stringMatching(/^data:video\/quicktime;base64,/) },
          ],
        }),
      ),
    );
    await expect(canvas.queryByRole("alert")).not.toBeInTheDocument();
  },
};
export const RejectedAttachment: Story = {
  args: { mode: "working", attachedFile: true },
  async play({ canvas, userEvent }) {
    const steer = canvas.getByRole("button", { name: "Steer turn" });
    await waitFor(() => expect(steer).toBeEnabled());
    const file = new File([new ArrayBuffer(32 * 1024 * 1024 + 1)], "IMG_5928 copy.mov");
    await userEvent.upload(canvas.getByLabelText("Upload files"), file);
    await userEvent.click(steer);
    await expect(await canvas.findByText(/Uploads exceed the 32 MiB limit/)).toBeVisible();
    await userEvent.click(canvas.getByRole("button", { name: "Dismiss error" }));
    await expect(canvas.getByRole("textbox")).toHaveFocus();
    await expect(canvas.queryByText(/Uploads exceed the 32 MiB limit/)).not.toBeInTheDocument();
    await userEvent.click(steer);
    await expect(await canvas.findByText(/Uploads exceed the 32 MiB limit/)).toBeVisible();
    await userEvent.click(canvas.getByRole("button", { name: "Remove IMG_5928 copy.mov" }));
    await expect(canvas.queryByRole("alert")).not.toBeInTheDocument();
    await expect(canvas.getByRole("textbox")).toHaveTextContent("Keep the reconnect list visible.");
    await expect(canvas.getByRole("button", { name: "Remove reconnect.md" })).toBeVisible();
    await expect(steer).toBeEnabled();
  },
};
export const RestoredDraftError: Story = {
  args: {
    draft: "Check the notes.",
    attachedFile: true,
    draftError: "Could not read reconnect.md.",
  },
  async play({ canvas, userEvent }) {
    await expect(await canvas.findByRole("alert")).toHaveTextContent(
      "Could not read reconnect.md.",
    );
    const field = canvas.getByRole("textbox");
    await userEvent.click(field);
    await userEvent.keyboard("!");
    await expect(canvas.queryByRole("alert")).not.toBeInTheDocument();
    await expect(canvas.getByRole("button", { name: "Remove reconnect.md" })).toBeVisible();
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

export const HookRunning: Story = {
  args: { mode: "working", hookRunning: true, quiet: true, draft: "" },
  async play({ canvas }) {
    await expect(canvas.getByText("Hook running")).toBeVisible();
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
export const GeminiCachedModel: Story = {
  args: { gemini: true, pendingCatalog: "cached" },
  async play({ canvas }) {
    await expect(
      await canvas.findByRole("button", {
        name: /^Model settings: Gemini 3 Pro,/,
      }),
    ).toBeDisabled();
    await expect(canvas.queryByText("Remote write guard")).toBeNull();
  },
};

export const GeminiPendingModel: Story = {
  args: { gemini: true, pendingCatalog: "cold" },
  async play({ canvas }) {
    await expect(
      await canvas.findByRole("button", { name: /^Model settings: Gemini,/ }),
    ).toBeDisabled();
    await expect(canvas.queryByText("Remote write guard")).toBeNull();
  },
};

export const GeminiRemoteWriteGuard: Story = {
  args: { gemini: true, onSettingsUpdate: fn() },
  async play({ canvas, canvasElement, args, userEvent }) {
    const page = within(canvasElement.ownerDocument.body);
    await userEvent.click(await canvas.findByRole("button", { name: /^Model settings:/ }));
    const permissions = await page.findByRole("combobox", { name: "Permissions" });
    const approval = await page.findByRole("combobox", { name: "Approval" });
    await expect(permissions).toHaveTextContent("Workspace");
    await expect(approval).toHaveTextContent("On request");
    await userEvent.click(approval);
    await userEvent.click(await page.findByRole("option", { name: /^Never/ }));
    await expect(args.onSettingsUpdate).toHaveBeenCalledWith({
      threadId: "preview",
      approvalPolicy: "never",
    });
    await waitFor(() => expect(approval).toHaveTextContent("Never"));
    const toggle = await page.findByRole("switch", { name: "Remote write guard" });
    await expect(toggle).toBeChecked();
    await userEvent.click(toggle);
    await expect(args.onSettingsUpdate).toHaveBeenCalledWith({
      threadId: "preview",
      remoteWriteGuard: false,
    });
    await waitFor(() => expect(toggle).not.toBeChecked());
  },
};

export const ContextUsage: Story = {
  async play({ canvas, canvasElement }) {
    const ring = canvas.getByRole("button", { name: /Context usage: 38%/ });
    ring.focus();
    await expect(
      await within(canvasElement.ownerDocument.body).findByRole("tooltip"),
    ).toHaveTextContent(/48,000 of 128,000 tokens/);
  },
};
