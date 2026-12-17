import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import SessionReviewComparison from "./SessionReviewComparison.svelte";

const meta = {
  title: "Client comparison/Session review",
  component: SessionReviewComparison,
  args: { state: "roster" },
  tags: ["paired"],
} satisfies Meta<typeof SessionReviewComparison>;
export default meta;
type Story = StoryObj<typeof meta>;

export const AgentTotals: Story = {
  async play({ canvas }) {
    await expect(canvas.getByTitle(/2 lines added, 3 lines removed/)).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent("+2 -3");
  },
};
export const FileReceipt: Story = {
  args: { state: "file" },
  async play({ canvas }) {
    await expect(await canvas.findByText("added.go", { exact: true })).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "added.go",
    );
  },
};
