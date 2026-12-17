import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, within } from "storybook/test";
import CoverageStockRewindFixture from "./CoverageStockRewindFixture.svelte";

const meta = {
  title: "Coverage/Existing thread rewind",
  component: CoverageStockRewindFixture,
  args: { scene: "list" },
  argTypes: {
    scene: {
      control: "select",
      options: ["list", "loading", "list-error", "empty", "edits", "no-edits", "preview-error"],
    },
  },
} satisfies Meta<typeof CoverageStockRewindFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

const choices = (canvasElement: HTMLElement) => within(canvasElement.ownerDocument.body);

export const UserMessages: Story = {
  async play({ canvasElement }) {
    await expect(
      await choices(canvasElement).findByRole("button", { name: "Check reopened sessions too." }),
    ).toBeEnabled();
  },
};
export const Loading: Story = {
  args: { scene: "loading" },
  async play({ canvasElement }) {
    await expect(await choices(canvasElement).findByRole("status")).toHaveTextContent("Loading");
  },
};
export const NoMessages: Story = {
  args: { scene: "empty" },
  async play({ canvasElement }) {
    await expect(
      await choices(canvasElement).findByText("No user messages available to rewind."),
    ).toBeVisible();
  },
};
export const ListUnavailable: Story = {
  args: { scene: "list-error" },
  async play({ canvasElement }) {
    await expect(await choices(canvasElement).findByRole("alert")).toHaveTextContent(
      "The request outcome is unknown",
    );
  },
};
export const Busy: Story = {
  args: { busy: true },
  async play({ canvasElement }) {
    await expect(
      await choices(canvasElement).findByRole("button", { name: "Check the parser." }),
    ).toBeDisabled();
  },
};
export const CapturedEdits: Story = {
  args: { scene: "edits" },
  async play({ canvasElement, userEvent }) {
    const dialog = choices(canvasElement);
    await userEvent.click(
      await dialog.findByRole("button", { name: "Check reopened sessions too." }),
    );
    await expect(await dialog.findByRole("button", { name: "Revert edits" })).toBeEnabled();
  },
};
export const NoCapturedEdits: Story = {
  args: { scene: "no-edits" },
  async play({ canvasElement, userEvent }) {
    const dialog = choices(canvasElement);
    await userEvent.click(await dialog.findByRole("button", { name: "Check the parser." }));
    await expect(await dialog.findByText("No captured workspace edits.")).toBeVisible();
    await expect(dialog.queryByRole("button", { name: "Revert edits" })).not.toBeInTheDocument();
  },
};
export const PreviewUnavailable: Story = {
  args: { scene: "preview-error" },
  async play({ canvasElement, userEvent }) {
    const dialog = choices(canvasElement);
    await userEvent.click(await dialog.findByRole("button", { name: "Check the parser." }));
    await expect(await dialog.findByText(/The request outcome is unknown/)).toBeVisible();
    await expect(dialog.getByRole("button", { name: "Keep edits" })).toBeEnabled();
  },
};
