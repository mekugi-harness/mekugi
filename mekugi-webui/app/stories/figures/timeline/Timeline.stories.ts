import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, userEvent } from "storybook/test";
import Transcript from "../../../src/lib/Transcript.svelte";
const meta = {
  title: "Conversation/Figures/Timeline",
  component: Transcript,
  args: { entries: [], onselect: fn() },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;
const axis = { label: "Elapsed", kind: "number", min: 0, max: 60, unit: "min" };
const decision = {
  title: "Release approval",
  lanes: [
    {
      label: "Release",
      spans: [
        { start: 0, end: 15, label: "Investigate" },
        { start: 15, end: 30, state: "pending" },
        { start: 30, end: 45, state: "blocked" },
        { start: 45, end: 60, state: "running", label: "Deploy" },
      ],
    },
    {
      label: "Tests",
      spans: [{ start: 5, end: 55, label: "Integration tests", state: "running" }],
    },
    { label: "Docs", spans: [{ start: 10, end: 35, label: "Release notes", state: "passed" }] },
  ],
  markers: [{ at: 45, label: "Approved", tone: "success" }],
};
function args(data: object) {
  return {
    entries: [
      { position: 1, seq: 1, turn: 1, text: "Which tasks ran in parallel?" },
      {
        position: 2,
        seq: 2,
        kind: "figure",
        text: JSON.stringify({ type: "timeline", version: 2, axis, ...data }),
      },
    ],
  };
}
export const DecisionBlockedWork: Story = {
  args: args(decision),
  async play({ canvas }) {
    const button = canvas.getByText("Integration tests").closest("button")!;
    await userEvent.click(button);
    await expect(
      canvas.getByText(/Integration tests · running · 5 min → 55 min · Duration 50 min/, {
        selector: "p",
      }),
    ).toBeVisible();
    await userEvent.tab();
    await expect(canvas.getByText("Release notes").closest("button")).toHaveFocus();
  },
};
const base = 1704067200;
export const ConcurrentBuilds: Story = {
  args: args({
    title: "Parallel builds",
    axis: { label: "Build", kind: "epoch_seconds", min: base, max: base + 60 },
    lanes: ["Linux", "macOS", "Windows"].map((label, i) => ({
      label,
      spans: [{ start: base + i * 5, end: base + 30 + i * 15, state: "running" }],
    })),
  }),
  async play({ canvas }) {
    await expect(
      canvas.getByText(/Linux · running · 2024-01-01 00:00:00 UTC/, { selector: "p" }),
    ).toBeVisible();
  },
};
export const MultipleMilestones: Story = {
  args: args({
    ...decision,
    markers: [
      { at: 15, label: "Review", tone: "info" },
      { at: 30, label: "Hold", tone: "warning" },
      ...decision.markers,
      { at: 60, label: "Live", tone: "success" },
    ],
  }),
};
export const ShortIntervals: Story = {
  args: args({
    title: "Build retries",
    lanes: [
      {
        label: "Runner",
        spans: [
          { start: 0, end: 0.5, state: "failed" },
          { start: 0.5, end: 1, state: "blocked" },
          { start: 1, end: 2, state: "passed" },
        ],
      },
    ],
  }),
  async play({ canvas }) {
    await userEvent.click(canvas.getByText("Exact intervals (3)"));
    const retry = canvas.getByText(/Runner · failed · 0 min → 0.5 min/, { selector: "li button" });
    await userEvent.click(retry);
    await expect(retry).toHaveAttribute("aria-pressed", "true");
  },
};
export const DenseTimeline: Story = {
  args: args({
    title: "Test shards",
    lanes: Array.from({ length: 16 }, (_, i) => ({
      label: "Shard " + (i + 1),
      spans: Array.from({ length: 8 }, (_slot, j) => ({
        start: j * 7,
        end: j * 7 + 3 + (i % 4),
        state: (i + j) % 5 ? "running" : "blocked",
      })),
    })),
  }),
  async play({ canvas }) {
    await userEvent.click(canvas.getByRole("button", { name: /Inspect 16 lanes/ }));
    await expect(canvas.getByRole("button", { name: /Collapse 16 lanes/ })).toBeVisible();
  },
};
export const TimelinePhone: Story = {
  args: args({ ...decision, title: "Release window", lanes: decision.lanes.slice(0, 2) }),
};
