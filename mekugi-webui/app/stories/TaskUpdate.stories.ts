import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import type { UiSpec } from "@codex-protocol/v2/UiSpec";
import type { Entry, Value } from "../src/lib/protocol";
import Transcript from "../src/lib/Transcript.svelte";

const task = {
  version: 1,
  root: "task",
  elements: {
    task: {
      type: "Card",
      props: {
        title: "Recover offline sessions",
        status: "active",
        subtitle: "Keep the last thread list available offline.",
        badge: "1 of 4",
      },
      children: ["lines"],
    },
    lines: { type: "Checklist", props: {}, children: ["1", "2", "3", "4"] },
    "1": {
      type: "CheckItem",
      props: { index: 1, label: "Restore the selected thread", status: "done" },
    },
    "2": {
      type: "CheckItem",
      props: {
        index: 2,
        label: "Replay queued changes after reconnecting to the same machine",
        status: "active",
      },
    },
    "3": {
      type: "CheckItem",
      props: { index: 3, label: "Verify on a second device", status: "blocked" },
    },
    "4": {
      type: "CheckItem",
      props: { index: 4, label: "Publish the release", status: "pending" },
    },
  },
} satisfies UiSpec;
const warning = {
  type: "Callout",
  props: {
    tone: "warn",
    title: "codex-example-2.json",
    body: "Line 3: blocked items need evidence.",
  },
} as const;
const entry = (value: Value): Entry => ({
  position: 1,
  seq: 1,
  kind: "tool",
  retainedFileChange: true,
  content: { turnId: "t", itemId: "task-ledger:write" },
  values: [{ kind: "op", ...value }],
});
const card = (uiSpec: UiSpec) =>
  entry({ uiSpec, inlineOnly: true, verb: "Edit", path: "/agent-work/codex-example-2.json" });
const meta = {
  title: "Conversation/Task update",
  component: Transcript,
  args: { entries: [card(task)], onselect: fn() },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;
export const Active: Story = {
  async play({ canvas }) {
    await expect(await canvas.findByText("Recover offline sessions")).toBeVisible();
    await expect(canvas.getAllByRole("listitem")).toHaveLength(4);
    await expect(canvas.getByRole("button", { name: "Details" })).toBeVisible();
    await expect(canvas.queryByText(/codex-example/)).not.toBeInTheDocument();
  },
};
export const Invalid: Story = {
  args: { entries: [card({ version: 1, root: "warning", elements: { warning } })] },
};
export const Previous: Story = {
  args: {
    entries: [
      card({
        version: 1,
        root: "history",
        elements: {
          ...task.elements,
          task: {
            ...task.elements.task,
            props: { ...task.elements.task.props, title: "Previous · Recover offline sessions" },
          },
          warning,
          history: { type: "Stack", props: { gap: 3 }, children: ["warning", "task"] },
        },
      }),
    ],
  },
};
export const Removed: Story = {
  args: {
    entries: [
      card({
        version: 1,
        root: "removed",
        elements: {
          removed: {
            type: "Card",
            props: { title: "Task file removed", subtitle: "codex-example-2.json" },
          },
        },
      }),
    ],
  },
};
export const Expired: Story = {
  args: { entries: [entry({ verb: "Task history expired", failed: true })] },
};
export const Unavailable: Story = {
  args: { entries: [entry({ verb: "Task history unavailable", failed: true })] },
};
export const WithFailure: Story = {
  args: {
    entries: [
      card(task),
      {
        position: 2,
        seq: 2,
        kind: "tool",
        outcome: "error",
        values: [
          {
            kind: "op",
            verb: "Ran",
            code: "bun test reconnect",
            failed: true,
            exitCode: 1,
            tail: ["Reconnect test failed: machine unavailable."],
          },
        ],
      },
    ],
  },
};
