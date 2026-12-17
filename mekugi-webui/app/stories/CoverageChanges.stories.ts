import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import DiffPanel from "../src/lib/DiffPanel.svelte";
import { preferences } from "../src/lib/preferences.svelte";
import type { SavedReview } from "../src/lib/protocol";

const workspace = "/work/mekugi";
const docDiff =
  "diff --git a/docs/reconnect.md b/docs/reconnect.md\n--- a/docs/reconnect.md\n+++ b/docs/reconnect.md\n@@ -1 +1 @@\n-Keep the list hidden.\n+Keep the last known threads visible.\n";
const callers = [
  { caller: "/root", count: 1, counts: { Added: 1, Removed: 1 } },
  { caller: "/root/review", count: 1, counts: { Added: 0, Removed: 0 } },
];
const review: SavedReview = {
  caller: "",
  workspace,
  fileCount: 2,
  coverage: "Complete",
  callers,
  counts: { Callers: { "/root": { Added: 1, Removed: 1 } }, Net: { Added: 1, Removed: 1 } },
  files: [
    {
      key: "reconnect",
      path: workspace + "/docs/reconnect.md",
      status: "M",
      diff: { Diff: docDiff },
      origins: [{ Change: "edit-1", Caller: "/root", Source: "shell" }],
      counts: { Added: 1, Removed: 1 },
    },
    {
      key: "icon",
      path: workspace + "/assets/connector.png",
      status: "A",
      diff: { Diff: "", Binary: true },
      origins: [],
      counts: { Added: 0, Removed: 0 },
    },
  ],
};
const meta = {
  title: "Coverage/Saved changes",
  component: DiffPanel,
  args: {
    review,
    caller: "",
    callers,
    callerLabel: (caller: string) => caller.split("/").at(-1) ?? caller,
    loading: false,
    oncaller: fn(),
    onpage: fn(),
    onretry: fn(),
  },
  beforeEach() {
    const previous = preferences.liveDiff;
    preferences.liveDiff = true;
    return () => {
      preferences.liveDiff = previous;
    };
  },
} satisfies Meta<typeof DiffPanel>;
export default meta;
type Story = StoryObj<typeof meta>;

export const MultipleFiles: Story = {
  async play({ canvas }) {
    await expect(canvas.getByRole("heading", { name: "Changes" }).parentElement).toHaveTextContent(
      /Saved Diff\s*·\s*2 files/,
    );
    await expect(canvas.getByText("reconnect.md", { exact: false })).toBeVisible();
    await expect(canvas.getByText("connector.png", { exact: false })).toBeVisible();
  },
};
export const FocusedFile: Story = {
  args: { focusPath: "docs/reconnect.md" },
  async play({ canvasElement }) {
    await expect(
      canvasElement.querySelector('[data-file="reconnect"] [data-diff-row="add"]'),
    ).toHaveTextContent("Keep the last known threads visible.");
  },
};
export const FilteredCaller: Story = {
  args: {
    caller: "/root",
    review: { ...review, caller: "/root", fileCount: 1, files: review.files.slice(0, 1) },
  },
  async play({ canvas }) {
    await expect(canvas.queryByText("connector.png", { exact: false })).not.toBeInTheDocument();
  },
};
export const EmptySavedChanges: Story = {
  args: { review: null, callers: [] },
  async play({ canvas }) {
    await expect(canvas.getByText(/No file changes recorded/)).toBeVisible();
  },
};
export const LoadingSavedChanges: Story = {
  args: { review: null, callers: [], loading: true },
  async play({ canvasElement }) {
    await expect(canvasElement.querySelector("[aria-busy=true]")).toBeVisible();
    await expect(canvasElement.querySelector("[data-slot=skeleton]")).toBeVisible();
  },
};
export const RetainedOnError: Story = {
  args: { error: "Could not refresh saved changes. The last successful read is shown." },
  async play({ canvas }) {
    await expect(canvas.getByRole("alert")).toHaveTextContent("last successful read");
    await expect(canvas.getByRole("button", { name: "Retry" })).toBeVisible();
    await expect(canvas.getByRole("heading", { name: "Changes" }).parentElement).toHaveTextContent(
      /Saved Diff\s*·\s*2 files/,
    );
  },
};
export const LiveDiffDisabled: Story = {
  beforeEach() {
    preferences.liveDiff = false;
  },
  async play({ canvas }) {
    await expect(canvas.queryByText("Live Diff", { exact: true })).not.toBeInTheDocument();
    await expect(canvas.getByRole("heading", { name: "Changes" }).parentElement).toHaveTextContent(
      /Saved Diff\s*·\s*2 files/,
    );
  },
};
