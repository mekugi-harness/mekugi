import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { fn } from "storybook/test";
import Roster from "../src/lib/Roster.svelte";
import { preferences } from "../src/lib/preferences.svelte";
import type { Agent } from "../src/lib/protocol";

const main: Agent = {
  name: "/root",
  label: "main",
  state: "idle",
  work: 1200,
  context: 22,
  window: 258400,
  inputTokens: 50,
  outputTokens: 60,
  usagePartial: true,
  tps: 7200,
  turns: 2,
  added: 5,
};
const meta = {
  title: "Workspace/Roster",
  component: Roster,
  args: { onselect: fn(), now: 0, selected: main.name, roster: { total: 1, agents: [main] } },
  beforeEach() {
    preferences.telemetry = "compact";
  },
} satisfies Meta<typeof Roster>;
export default meta;
type Story = StoryObj<typeof meta>;
export const ContextWindow: Story = {};
export const Minimal: Story = {
  beforeEach() {
    preferences.telemetry = "minimal";
  },
};
export const Detailed: Story = {
  beforeEach() {
    preferences.telemetry = "detailed";
  },
  args: {
    roster: {
      total: 2,
      agents: [
        main,
        {
          name: "/root/check",
          label: "check",
          state: "working",
          depth: 1,
          activity: "Checking files",
          context: 237000,
          window: 258400,
          contextEstimated: true,
          roundtrips: 8,
          cost: 0.52,
          skills: ["commit"],
        },
      ],
    },
  },
};
export const UsagePending: Story = {
  args: { roster: { total: 1, agents: [{ name: "/root", label: "main", state: "working" }] } },
};
export const UsageWithoutContext: Story = {
  args: { roster: { total: 1, agents: [{ ...main, context: undefined, window: undefined }] } },
};
