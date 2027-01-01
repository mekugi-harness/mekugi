import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, waitFor, within } from "storybook/test";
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
    const previousLive = preferences.liveDiff;
    const previousWrap = preferences.diffWrap;
    preferences.liveDiff = true;
    preferences.diffWrap = true;
    return () => {
      preferences.liveDiff = previousLive;
      preferences.diffWrap = previousWrap;
    };
  },
} satisfies Meta<typeof DiffPanel>;
export default meta;
type Story = StoryObj<typeof meta>;

export const MultipleFiles: Story = {
  async play({ canvas, userEvent }) {
    await expect(canvas.getByText(/Saved Diff/)).toHaveTextContent(/Saved Diff\s*·\s*2 files/);
    await expect(canvas.getByText("reconnect.md", { exact: false })).toBeVisible();
    await expect(canvas.getByText("connector.png", { exact: false })).toBeVisible();
    const collapse = canvas.getByRole("button", { name: "Collapse all" });
    const heading = canvas.getByRole("heading", { name: "Changes" }).getBoundingClientRect();
    await expect(collapse.getBoundingClientRect().top).toBeLessThan(heading.bottom);
    await userEvent.click(collapse);
    await expect(canvas.queryByText("Binary content changed.")).not.toBeInTheDocument();
    await userEvent.click(canvas.getByRole("button", { name: "Expand all" }));
    await expect(canvas.getByText("Binary content changed.")).toBeVisible();
  },
};
export const CallerMenu: Story = {
  args: {
    review: {
      ...review,
      fileCount: 22,
      counts: {
        Callers: { "/root": { Added: 700, Removed: 480 } },
        Net: { Added: 700, Removed: 480 },
      },
    },
    callers: [{ caller: "/root", count: 22, counts: { Added: 700, Removed: 480 } }],
    callerLabel: () => "main",
  },
  async play({ canvas, canvasElement, userEvent }) {
    await userEvent.click(canvas.getByRole("combobox", { name: "Caller" }));
    const menu = within(canvasElement.ownerDocument.body);
    const all = await menu.findByRole("option", { name: /All callers/ });
    await expect(all).toHaveTextContent(/\+700\s*−480\s*·\s*22 files/);
    const added = within(all).getByText("+700");
    const removed = within(all).getByText("−480");
    await expect(getComputedStyle(added).fontFamily).toMatch(/mono/i);
    await expect(getComputedStyle(added).color).not.toEqual(getComputedStyle(removed).color);
  },
};
export const FocusedFile: Story = {
  args: { focusPath: "docs/reconnect.md" },
  async play({ canvasElement }) {
    const file = canvasElement.querySelector('[data-file="reconnect"]')!;
    await expect(file.querySelector('[data-diff-row="add"]')).toHaveTextContent(
      "Keep the last known threads visible.",
    );
    const frame = file.getBoundingClientRect();
    const row = file.querySelector('[data-diff-row="add"]')!.getBoundingClientRect();
    await expect(row.left).toBeCloseTo(frame.left, 0);
    await expect(row.right).toBeCloseTo(frame.right, 0);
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
    await expect(canvas.getByText(/Saved Diff/)).toHaveTextContent(/Saved Diff\s*·\s*2 files/);
  },
};
export const LiveDiffDisabled: Story = {
  beforeEach() {
    preferences.liveDiff = false;
  },
  async play({ canvas }) {
    await expect(canvas.queryByText("Live Diff", { exact: true })).not.toBeInTheDocument();
    await expect(canvas.getByText(/Saved Diff/)).toHaveTextContent(/Saved Diff\s*·\s*2 files/);
  },
};

const path = workspace + "/config.ini";
function edit(id: string, before: number, after: number) {
  return {
    key: path,
    path,
    status: "M",
    counts: { Added: 1, Removed: 1 },
    origins: [{ Change: id, Caller: "/root", Source: "File edit" }],
    diff: {
      Diff: "@@ -1 +1 @@\n-timeout = " + before + "\n+timeout = " + after + "\n",
    },
  };
}
const first = edit("amber1", 10, 30);
const corrected = edit("amber2", 30, 60);
const steps = [edit("amber2", 30, 45), edit("amber3", 45, 60)];
const grouped: SavedReview = {
  ...review,
  coverage: "",
  fileCount: 1,
  files: [
    { ...edit("amber1", 10, 60), origins: [first, ...steps].flatMap((file) => file.origins) },
  ],
  turns: [
    {
      turnId: "second",
      number: 2,
      prompt: "Actually, make the timeout 60 seconds",
      changeIds: ["amber2", "amber3"],
      filePaths: [path],
      additions: 1,
      deletions: 1,
    },
    {
      turnId: "first",
      number: 1,
      prompt: "Increase the timeout",
      changeIds: ["amber1"],
      filePaths: [path],
      additions: 1,
      deletions: 1,
    },
  ],
};
const byTurn: Story["args"] = {
  review: grouped,
  readReview: async (ids: string[], signal: AbortSignal, cursor?: string, capturePath?: string) => {
    if (cursor) return { files: [] };
    signal.throwIfAborted();
    if (capturePath)
      return { files: [first, ...steps].filter((file) => ids.includes(file.origins[0].Change)) };
    if (ids[0] === "amber1") return { files: [first] };
    return {
      files: [{ ...corrected, origins: steps.flatMap((file) => file.origins) }],
    };
  },
};
export const LatestTurn: Story = { args: byTurn };

export const RestoredInTurn: Story = {
  args: {
    review: {
      ...grouped,
      files: [],
      fileCount: 0,
      turns: [
        {
          ...grouped.turns![0],
          prompt: "Try a longer timeout, then restore it",
          additions: 0,
          deletions: 0,
        },
      ],
    },
    readReview: async (
      _ids: string[],
      _signal: AbortSignal,
      _cursor?: string,
      capturePath?: string,
    ) => ({
      files: capturePath
        ? [steps[0], edit("amber3", 45, 30)]
        : [
            {
              ...corrected,
              status: "=",
              diff: { Diff: "" },
              counts: { Added: 0, Removed: 0 },
              origins: steps.flatMap((file) => file.origins),
            },
          ],
    }),
  },
  async play({ canvas, userEvent }) {
    await expect(await canvas.findByText("No net change.")).toBeVisible();
    await userEvent.click(canvas.getByRole("button", { name: "Show changes (2)" }));
    await expect(await canvas.findByRole("button", { name: "Copy amber3" })).toBeVisible();
  },
};
export const ByTurn: Story = {
  args: byTurn,
  async play({ canvas, userEvent }) {
    const show = await canvas.findByRole("button", { name: /Show changes/ });
    await expect(canvas.queryByText("amber2")).not.toBeInTheDocument();
    await expect(canvas.getByRole("button", { name: /Turn 1/ })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    await expect(show).toHaveAccessibleName("Show changes (2)");
    await userEvent.click(canvas.getByRole("button", { name: /Turn 1/ }));
    await waitFor(() =>
      expect(canvas.queryAllByText("config.ini", { exact: false })).toHaveLength(2),
    );
  },
};
export const OriginalChanges: Story = {
  args: byTurn,
  async play({ canvas, userEvent, canvasElement }) {
    await userEvent.click(await canvas.findByRole("button", { name: /Show changes/ }));
    await expect(await canvas.findByRole("button", { name: "Copy amber3" })).toBeVisible();
    const patches = canvasElement.querySelectorAll("[data-diff-row=add]");
    await expect(patches[0]).toHaveTextContent("timeout = 45");
    await expect(patches[1]).toHaveTextContent("timeout = 60");
  },
};
export const AllChanges: Story = {
  args: byTurn,
  async play({ canvas, userEvent, canvasElement }) {
    await userEvent.click(canvas.getByRole("combobox", { name: /Group changes/ }));
    await userEvent.click(
      await within(canvasElement.ownerDocument.body).findByRole("option", {
        name: "All changes",
      }),
    );
    await expect(canvas.queryByText("Turn 2")).not.toBeInTheDocument();
    await expect(canvas.getByRole("button", { name: "Show changes (3)" })).toBeVisible();
    await expect(canvasElement.querySelector("[data-diff-row=remove]")).toHaveTextContent(
      "timeout = 10",
    );
  },
};

export const LineWrappingToggle: Story = {
  args: {
    review: {
      ...review,
      fileCount: 1,
      files: [
        {
          key: "long",
          path: workspace + "/docs/long-line.md",
          status: "A",
          diff: {
            AfterPath: workspace + "/docs/long-line.md",
            Diff: "diff --git a/docs/long-line.md b/docs/long-line.md\nnew file mode 100644\n--- /dev/null\n+++ b/docs/long-line.md\n@@ -0,0 +1,2 @@\n+Task: Keep long diff lines wrapped by default in the narrow changes panel so the reader does not need to scroll horizontally.\n+Second line with extra context to verify toggling wrapping off restores horizontal scrolling.\n",
          },
          origins: [],
          counts: { Added: 2, Removed: 0 },
        },
      ],
    },
  },
  async play({ canvas, canvasElement, userEvent }) {
    const toggle = canvas.getByRole("button", { name: "Disable line wrapping" });
    await expect(toggle).toHaveAttribute("aria-pressed", "true");
    const row = canvasElement.querySelector<HTMLElement>("[data-diff-row=add]");
    await expect(row).not.toBeNull();
    // Newly created file omits the empty old line-number column: 1 number + 1 sign + 1 code cell = 3 children.
    await expect(row!.children.length).toBe(3);
    const codeCell = row!.lastElementChild as HTMLElement;
    await expect(codeCell).toHaveClass("whitespace-pre-wrap");

    await userEvent.click(toggle);
    const enable = canvas.getByRole("button", { name: "Enable line wrapping" });
    await expect(enable).toHaveAttribute("aria-pressed", "false");
    await expect(codeCell).toHaveClass("whitespace-pre");

    await userEvent.click(enable);
    await expect(canvas.getByRole("button", { name: "Disable line wrapping" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    await expect(codeCell).toHaveClass("whitespace-pre-wrap");
  },
};
