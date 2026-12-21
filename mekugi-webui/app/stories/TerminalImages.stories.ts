import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import TerminalImageFixture from "./TerminalImageFixture.svelte";

const meta = {
  title: "Terminal/Image previews",
  component: TerminalImageFixture,
  args: { mode: "native-hidpi" },
  argTypes: {
    mode: { control: "select", options: ["native-hidpi", "comparison", "composer"] },
  },
  tags: ["tui-only"],
} satisfies Meta<typeof TerminalImageFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const NativeHiDPI: Story = {
  args: { mode: "native-hidpi" },
  async play({ canvas }) {
    const frame = await canvas.findByLabelText("Terminal frame output");
    await expect(frame).toHaveTextContent("image_preview_sample.png");
    await expect(await canvas.findByAltText("HiDPI Kitty inline image preview")).toBeVisible();
  },
};

export const HiDPIVsLegacy: Story = {
  args: { mode: "comparison" },
  async play({ canvas }) {
    await expect(await canvas.findByAltText("Legacy blurry inline image preview")).toBeVisible();
    await expect(await canvas.findByAltText("HiDPI Kitty inline image preview")).toBeVisible();
  },
};

export const ComposerNativeThumbnails: Story = {
  args: { mode: "composer" },
  async play({ canvas }) {
    const frame = await canvas.findByLabelText("Terminal frame output");
    await expect(frame).toHaveTextContent("#1");
    await expect(frame).toHaveTextContent("#2");
    await expect(canvas.getByAltText("Composer thumbnail #1")).toBeVisible();
    await expect(canvas.getByAltText("Composer thumbnail #2")).toBeVisible();
  },
};
