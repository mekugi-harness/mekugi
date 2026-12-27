import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, within } from "storybook/test";
import { acp, AcpMachineState } from "../src/lib/acp.svelte";
import { hub, Machine } from "../src/lib/hub.svelte";
import Settings from "../src/lib/Settings.svelte";
import { preferences, presetValues } from "../src/lib/preferences.svelte";

const meta = {
  title: "Workspace/Settings",
  component: Settings,
  args: { onclose: fn() },
  argTypes: {
    initial: {
      control: "select",
      options: ["Appearance", "Conversation", "Shortcuts", "Machines", "Agents"],
    },
  },
  beforeEach() {
    Object.assign(preferences, presetValues.focus, { liveDiff: true });
  },
} satisfies Meta<typeof Settings>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Appearance: Story = { args: { initial: "Appearance" } };
export const Conversation: Story = { args: { initial: "Conversation" } };
export const Shortcuts: Story = { args: { initial: "Shortcuts" } };
export const DebugPreset: Story = {
  args: { initial: "Conversation" },
  beforeEach() {
    Object.assign(preferences, presetValues.debug, { liveDiff: false });
  },
};
export const AddMachine: Story = { args: { initial: "Machines" } };
export const PhoneMenu: Story = { globals: { viewport: { value: "phone" } } };

export const SavedMachines: Story = {
  tags: ["webui-only"],
  args: { initial: "Machines" },
  beforeEach() {
    const machine = new Machine("MacBook · Demo", "http://127.0.0.1:17778", "fixture", "demo");
    machine.connection = "open";
    hub.machines = [machine];
    return () => {
      hub.machines = [];
    };
  },
};

export const AgentsSignIn: Story = {
  tags: ["webui-only"],
  args: { initial: "Agents" },
  beforeEach() {
    const machine = new Machine("arch-dev", "http://127.0.0.1:17840", "fixture", "demo-gemini");
    machine.connection = "open";
    hub.machines = [machine];
    const state = new AcpMachineState(machine);
    state.connection = "open";
    state.agents = [
      {
        id: "gemini",
        label: "Gemini",
        kind: "gemini",
        ready: false,
        error:
          "Gemini session cookies missing. Import Google cookies for an account with Mekugi Devbox connected.",
      },
    ];
    acp.machines.set(machine.id, state);
    return () => {
      acp.machines.delete(machine.id);
      hub.machines = [];
    };
  },
  async play() {
    const canvas = within(document.body);
    await expect(await canvas.findByText("External agents")).toBeVisible();
    await expect(canvas.getByText("Sign in required")).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Import cookies" })).toBeVisible();
    await expect(document.body.querySelector('svg[data-brand="gemini"]')).not.toBeNull();
  },
};

export const AgentsConnected: Story = {
  tags: ["webui-only"],
  args: { initial: "Agents" },
  beforeEach() {
    const machine = new Machine("arch-dev", "http://127.0.0.1:17840", "fixture", "demo-gemini-ok");
    machine.connection = "open";
    hub.machines = [machine];
    const state = new AcpMachineState(machine);
    state.connection = "open";
    state.agents = [{ id: "gemini", label: "Gemini", kind: "gemini", ready: true }];
    state.agentAuthDetails.set("gemini", {
      email: "dev@example.com",
      devboxMcp: { id: "custom_mcp__devbox-1", name: "Mekugi Devbox" },
      defaultAccountId: "dev@example.com",
      accounts: [
        {
          id: "dev@example.com",
          email: "dev@example.com",
          connected: true,
          devboxMcp: { id: "custom_mcp__devbox-1", name: "Mekugi Devbox" },
          usage: {
            fiveHour: { usedPercent: 15, remainingPercent: 85 },
            weekly: { usedPercent: 25, remainingPercent: 75 },
            fetchedAt: 1700000000000,
          },
        },
        {
          id: "backup@example.com",
          email: "backup@example.com",
          connected: true,
          devboxMcp: { id: "custom_mcp__devbox-2", name: "Mekugi Devbox" },
          usage: {
            fiveHour: { usedPercent: 70, remainingPercent: 30 },
            weekly: { usedPercent: 50, remainingPercent: 50 },
            fetchedAt: 1700000000000,
          },
        },
      ],
    });
    acp.machines.set(machine.id, state);
    return () => {
      acp.machines.delete(machine.id);
      hub.machines = [];
    };
  },
  async play() {
    const canvas = within(document.body);
    await expect(await canvas.findByText("dev@example.com")).toBeVisible();
    await expect(canvas.getByText("backup@example.com")).toBeVisible();
    await expect(canvas.getAllByText("Default").length).toBeGreaterThanOrEqual(1);
    await expect(canvas.getAllByText(/Mekugi Devbox/).length).toBeGreaterThanOrEqual(2);
    await expect(canvas.getByRole("button", { name: "Add / replace account" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Sign out all" })).toBeVisible();
  },
};
