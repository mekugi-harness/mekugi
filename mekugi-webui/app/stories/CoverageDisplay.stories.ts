import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, within } from "storybook/test";
import CoverageDisplayFixture from "./CoverageDisplayFixture.svelte";

const meta = {
  title: "Coverage/Display settings",
  component: CoverageDisplayFixture,
} satisfies Meta<typeof CoverageDisplayFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const HiddenHooks: Story = {
  async play({ canvasElement }) {
    const page = within(canvasElement.ownerDocument.body);
    const menu = within(await page.findByRole("dialog"));
    await expect(menu.getByRole("switch", { name: "Predictions" })).toBeVisible();
    const hooks = menu.getByRole("button", { name: /Hooks/ });
    await expect(hooks.querySelectorAll("kbd")).toHaveLength(3);
  },
};
export const SideThread: Story = {
  args: { hiddenHooks: 0, predictionsAvailable: false },
};
