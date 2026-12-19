import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import Transcript from "../../../src/lib/Transcript.svelte";
import type { Item, State } from "../../../src/lib/figures/status/model";

const meta = {
  title: "Conversation/Figures/Status",
  component: Transcript,
  args: { entries: [], onselect: fn() },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;
const run = { label: "View workflow run", url: "https://example.org/actions/runs/42" };
function story(data: object, question = "How did the release build go?"): Story {
  return {
    args: {
      entries: [
        { position: 1, seq: 1, turn: 1, text: question },
        { position: 2, seq: 2, kind: "figure", text: JSON.stringify({ version: 2, ...data }) },
      ],
    },
  };
}
function checks(
  aggregate: State,
  items: Item[],
  layout = "summary",
  title = "Release checks",
  question?: string,
): Story {
  const counts = {
    total: items.length,
    passed: 0,
    failed: 0,
    running: 0,
    pending: 0,
    blocked: 0,
    skipped: 0,
    cancelled: 0,
    unknown: 0,
  };
  for (const item of items) counts[item.state]++;
  return story(
    {
      type: "status",
      title,
      layout,
      items,
      aggregate,
      counts,
      ...(layout === "summary" ? { meta: ["Attempt 2", "a605073"], links: [run] } : {}),
    },
    question,
  );
}
const passed = (label: string): Item => ({ label, state: "passed" });
export const CIAllPassed = checks(
  "passed",
  ["Format", "Lint", "Linux (amd64)", "Linux (arm64)", "macOS (arm64)", "Package"].map(passed),
);
export const CIMixedProgress = checks("running", [
  passed("Format"),
  {
    label:
      "Integration tests for the native app server and browser session transport on macOS (arm64)",
    state: "running",
  },
  { label: "Package", state: "pending" },
]);
export const CIFailedChecks = checks("failed", [
  passed("Build"),
  {
    label: "Race tests",
    state: "failed",
    detail: "Timed out waiting for the worker after 30 seconds.",
  },
  { label: "Publish", state: "blocked" },
]);
export const VerificationChecklist = checks(
  "passed",
  [
    passed("Replayed the saved session without a network connection."),
    passed("Verified that the entire job name wraps on a phone and stays selectable."),
    passed("Checked the terminal output at 24 and 76 columns."),
  ],
  "list",
  "Verification",
  "What did you verify?",
);
export const InlineConfirmation: Story = {
  ...checks("passed", [passed("Moved to review")], "inline", "OPS-42", "Move OPS-42 to review."),
  async play({ canvas }) {
    const figure = canvas.getByRole("figure");
    await expect(figure).toHaveStyle({ borderTopWidth: "0px", paddingTop: "0px" });
  },
};
export const StatusTable: Story = {
  ...story({
    type: "table",
    title: "Runner matrix",
    columns: ["Runner", "Result", "Time change", "Evidence"],
    rows: [
      [
        { kind: "badge", label: "Linux" },
        { kind: "status", state: "passed" },
        {
          kind: "value",
          value: -9,
          unit: "s",
          delta: true,
          better: "lower",
          interpretation: "favorable",
        },
        { kind: "link", ...run },
      ],
      ["macOS", { kind: "status", state: "running" }, 0, null],
      [
        "Windows",
        { kind: "status", state: "failed" },
        {
          kind: "value",
          value: 12,
          display: "+12 s",
          delta: true,
          better: "lower",
          interpretation: "unfavorable",
        },
        false,
      ],
    ],
  }),
  async play({ canvas }) {
    await expect(canvas.getByRole("link", { name: run.label })).toHaveAttribute("href", run.url);
  },
};
export const CancelledAndSkipped = checks("cancelled", [
  passed("Build"),
  { label: "Signing", state: "cancelled" },
  { label: "Upload", state: "skipped" },
  { label: "Mirror", state: "unknown" },
]);
