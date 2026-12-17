import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import type { UiSpec } from "@codex-protocol/v2/UiSpec";
import InlineUi from "../src/lib/InlineUi.svelte";

const checks = {
  version: 1,
  root: "card",
  elements: {
    card: {
      type: "Card",
      props: {
        title: "Reconnect checks",
        subtitle: "Keep the last thread list available offline.",
        badge: "2 of 4",
      },
      children: ["list", "details"],
    },
    list: {
      type: "Checklist",
      props: {},
      children: ["selection", "draft", "edits", "credentials"],
    },
    selection: {
      type: "CheckItem",
      props: { label: "Restore the selected thread", status: "done" },
    },
    draft: { type: "CheckItem", props: { label: "Preserve unsent drafts", status: "done" } },
    edits: {
      type: "CheckItem",
      props: { label: "Replay pending edits", status: "active" },
      children: ["proof"],
    },
    proof: { type: "Text", props: { body: "3 changes queued", muted: true } },
    credentials: { type: "CheckItem", props: { label: "Refresh credentials", status: "pending" } },
    details: { type: "Collapsible", props: { label: "Test results" }, children: ["results"] },
    results: {
      type: "Table",
      props: {
        columns: ["Suite", "Passed", "Duration"],
        rows: [
          ["Thread history", "42", "1.8 s"],
          ["Drafts", "12", "0.6 s"],
        ],
      },
    },
  },
} satisfies UiSpec;

const meta = {
  title: "Conversation/Inline UI",
  component: InlineUi,
  args: { spec: checks },
} satisfies Meta<typeof InlineUi>;
export default meta;
type Story = StoryObj<typeof meta>;
export const BarChart: Story = {
  args: {
    spec: {
      version: 1,
      root: "chart",
      elements: {
        chart: {
          type: "BarChart",
          props: {
            title: "Checks passed",
            rows: [
              { label: "Browser", value: 9 },
              { label: "Terminal", value: 7 },
              { label: "Skipped", value: 0 },
            ],
          },
        },
      },
      fallbackText: "Checks passed: Browser 9, Terminal 7, Skipped 0.",
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Checks passed")).toBeVisible();
    await expect(canvas.getByText("Browser")).toBeVisible();
    await expect(canvas.getByText("0")).toBeVisible();
  },
};
export const InProgress: Story = {
  async play({ canvas }) {
    await expect(canvas.getByText("3 changes queued")).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Test results" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
  },
};
export const Expanded: Story = {
  args: {
    spec: {
      ...checks,
      elements: {
        ...checks.elements,
        details: {
          ...checks.elements.details,
          props: { label: "Test results", defaultOpen: true },
        },
      },
    },
  },
  async play({ canvas }) {
    await expect(await canvas.findByRole("table")).toBeVisible();
  },
};
export const Blocked: Story = {
  args: {
    spec: {
      ...checks,
      elements: {
        ...checks.elements,
        credentials: {
          type: "CheckItem",
          props: { label: "Refresh credentials", status: "blocked" },
          children: ["notice"],
        },
        notice: {
          type: "Callout",
          props: { tone: "warn", body: "Sign in again to refresh this machine." },
        },
      },
    },
  },
};
export const Summary: Story = {
  args: {
    spec: {
      version: 1,
      root: "stack",
      elements: {
        stack: { type: "Stack", props: { gap: 3 }, children: ["state", "facts"] },
        state: { type: "Badge", props: { label: "Ready", tone: "success" } },
        facts: {
          type: "KeyValue",
          props: {
            rows: [
              { key: "Machine", value: "MacBook Pro" },
              { key: "Branch", value: "fix/reconnect" },
            ],
          },
        },
      },
    },
  },
};
export const Unsupported: Story = {
  args: {
    spec: { version: 2, root: "new", elements: {}, fallbackText: "All reconnect checks passed." },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("All reconnect checks passed.")).toBeVisible();
  },
};
