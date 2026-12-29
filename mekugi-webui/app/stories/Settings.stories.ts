import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, within } from "storybook/test";
import { geminiCatalog } from "./models";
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
    machine.gemini = { saved: [] };
    return () => {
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
    machine.gemini = { saved: geminiCatalog.gemini.accounts, catalog: geminiCatalog };
    return () => {
      hub.machines = [];
    };
  },
  async play() {
    const canvas = within(document.body);
    await expect(await canvas.findByText("ada@example.org")).toBeVisible();
    await expect(canvas.getByText("backup@example.org")).toBeVisible();
    await expect(canvas.getAllByText("Default").length).toBeGreaterThanOrEqual(1);
    await expect(canvas.getByText("5h 85% · wk 75% left")).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Add / replace account" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Sign out all" })).toBeVisible();
  },
};
