import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, within } from "storybook/test";
import { hub, Machine } from "../src/lib/hub.svelte";
import Settings from "../src/lib/Settings.svelte";

const meta = {
  title: "Coverage/Saved machine settings",
  component: Settings,
  tags: ["webui-only"],
  args: { initial: "Machines", onclose: fn() },
  beforeEach() {
    const previous = hub.machines;
    const fleet = [
      ["Studio laptop", "open", undefined],
      ["Build workstation", "reconnecting", undefined],
      ["Render workstation", "required", "This token was refused by the connector."],
      ["Travel laptop", "lost", "Cannot reach the connector."],
    ] as const;
    hub.machines = fleet.map(([name, connection, error], index) => {
      const machine = new Machine(
        name,
        `https://preview-${index}.example.invalid`,
        "fixture",
        `settings-${index}`,
      );
      machine.connection = connection;
      machine.error = error;
      return machine;
    });
    return () => {
      hub.machines = previous;
    };
  },
} satisfies Meta<typeof Settings>;
export default meta;
type Story = StoryObj<typeof meta>;

export const MixedFleet: Story = {
  async play() {
    const canvas = within(document.body);
    await expect(canvas.getByText("Connected", { exact: true })).toBeVisible();
    await expect(canvas.getByText("This token was refused by the connector.")).toBeVisible();
    await expect(canvas.getByText("Cannot reach the connector.")).toBeVisible();
  },
};
export const PhoneFleet: Story = {
  globals: { viewport: { value: "phone" } },
  async play() {
    const canvas = within(document.body);
    await expect(canvas.getByRole("button", { name: "Actions for Studio laptop" })).toBeVisible();
    await expect(canvas.getByRole("button", { name: "Add machine" })).toBeVisible();
  },
};
