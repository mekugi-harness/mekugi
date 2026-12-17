import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import CoverageRosterFixture from "./CoverageRosterFixture.svelte";
import { preferences } from "../src/lib/preferences.svelte";
import type { Agent } from "../src/lib/protocol";

const main: Agent = {
  name: "/root",
  label: "main",
  thread: "main",
  state: "working",
  activity: "Review changes",
  context: 35000,
  window: 100000,
};
const nested: Agent[] = [
  main,
  {
    name: "/root/snapshot",
    label: "snapshot",
    thread: "snapshot",
    depth: 1,
    state: "waiting",
    wait: {
      label: "Waiting for captures",
      waits: [{ name: "/root/snapshot/phone", status: "running" }],
    },
  },
  {
    name: "/root/snapshot/phone",
    label: "snapshot/phone",
    depth: 2,
    state: "working",
    activity: "Rendering phone width",
    context: 88000,
    window: 100000,
  },
  {
    name: "/root/snapshot/phone/contrast",
    label: "snapshot/phone/contrast",
    depth: 3,
    state: "error",
  },
  {
    name: "/root/verify",
    label: "verify",
    depth: 1,
    state: "done",
    context: 97000,
    window: 100000,
  },
  { name: "/root/writeup", label: "writeup", depth: 1, state: "paused" },
  { name: "/root/notes", label: "notes", depth: 1, state: "idle" },
];
const meta = {
  title: "Coverage/Agent roster",
  component: CoverageRosterFixture,
  args: {
    roster: { total: nested.length, agents: nested },
    now: 0,
    selected: main.name,
    onselect: fn(),
  },
  beforeEach() {
    const previous = preferences.telemetry;
    preferences.telemetry = "compact";
    return () => {
      preferences.telemetry = previous;
    };
  },
} satisfies Meta<typeof CoverageRosterFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const NestedAgents: Story = {
  async play({ canvas }) {
    await expect(canvas.getByText("contrast", { exact: true })).toBeVisible();
    await expect(canvas.getByText("1 error", { exact: true })).toBeVisible();
  },
};
export const ManyAgents: Story = {
  args: {
    roster: {
      total: 16,
      agents: [
        ...nested,
        ...Array.from({ length: 9 }, (_, index): Agent => ({
          name: `/root/worker-${index + 1}`,
          label: `worker-${index + 1}`,
          depth: 1,
          state: (["waiting", "working", "done", "idle"] as const)[index % 4],
          activity: "Checking fixture sources",
        })),
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("worker-9", { exact: true })).toBeVisible();
  },
};
export const LoadingAgents: Story = {
  args: { loading: true, roster: { total: 0, agents: [] } },
  async play({ canvas }) {
    await expect(canvas.getByLabelText("Loading agents")).toBeVisible();
  },
};
export const NoAgents: Story = {
  args: { roster: { total: 0, agents: [] } },
  async play({ canvas }) {
    await expect(canvas.getByText(/No agents have started/)).toBeVisible();
  },
};
export const RetainedEditTotals: Story = {
  args: {
    net: { Added: 13, Removed: 2 },
    lines: { main: { Added: 3, Removed: 1 }, snapshot: { Added: 10, Removed: 2 } },
  },
  async play({ canvas }) {
    await expect(canvas.getByTitle(/13 lines added, 2 lines removed/)).toBeVisible();
  },
};
