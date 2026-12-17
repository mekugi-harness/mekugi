import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { fn } from "storybook/test";
import Settings from "../src/lib/Settings.svelte";
import { preferences, presetValues } from "../src/lib/preferences.svelte";

const meta = {
  title: "Workspace/Settings",
  component: Settings,
  args: { onclose: fn() },
  argTypes: {
    initial: { control: "select", options: ["Appearance", "Conversation", "Machines"] },
  },
  beforeEach() {
    Object.assign(preferences, presetValues.focus, { liveDiff: true });
  },
} satisfies Meta<typeof Settings>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Appearance: Story = { args: { initial: "Appearance" } };
export const Conversation: Story = { args: { initial: "Conversation" } };
export const DebugPreset: Story = {
  args: { initial: "Conversation" },
  beforeEach() {
    Object.assign(preferences, presetValues.debug, { liveDiff: false });
  },
};
export const AddMachine: Story = { args: { initial: "Machines" } };
export const PhoneMenu: Story = { globals: { viewport: { value: "phone" } } };
