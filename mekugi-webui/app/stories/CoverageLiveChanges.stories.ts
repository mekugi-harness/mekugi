import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import LiveSource from "../src/lib/LiveSource.svelte";
import type { Preview } from "../src/lib/protocol";

const base: Preview = {
  ID: "live-1",
  Workspace: "/work/mekugi",
  Caller: "/root/review",
  Thread: "preview",
  Status: "Editing",
  Tool: "fs",
  Files: [
    {
      Path: "/work/mekugi/docs/connection.md",
      Action: "M",
      Diff: "--- a/docs/connection.md\n+++ b/docs/connection.md\n@@ -1 +1 @@\n-The list clears.\n+The list stays visible.",
    },
  ],
};
const meta = {
  title: "Coverage/Live edits",
  component: LiveSource,
  args: { previews: [base], owner: "/root", onsaved: fn() },
} satisfies Meta<typeof LiveSource>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Writing: Story = {
  async play({ canvas }) {
    await expect(canvas.getByRole("region", { name: "Live edits" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Hide Live Diff" })).toBeVisible();
  },
};
export const Settling: Story = {
  args: { previews: [{ ...base, Settling: true }] },
  async play({ canvas }) {
    await expect(canvas.getAllByText("Settling", { exact: true })[0]).toBeVisible();
  },
};
export const SavedDiffAvailable: Story = {
  args: { previews: [{ ...base, Settling: true, SavedPath: "docs/connection.md" }] },
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Saved Diff" })).toBeVisible();
  },
};
export const ConcurrentEdits: Story = {
  args: {
    previews: [
      base,
      {
        ...base,
        ID: "live-2",
        Caller: "User shell",
        Tool: "shell",
        Files: [
          {
            Path: "/work/mekugi/README.md",
            Action: "A",
            Diff: "@@ -0,0 +1 @@\n+Repository notes.",
          },
        ],
      },
    ],
  },
  async play({ canvas }) {
    await expect(canvas.getAllByRole("article")).toHaveLength(2);
    await expect(canvas.getByText("User shell", { exact: true })).toBeVisible();
  },
};
