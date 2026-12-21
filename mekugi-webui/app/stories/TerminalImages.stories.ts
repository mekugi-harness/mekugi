import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import TerminalCatalogFixture from "./TerminalCatalogFixture.svelte";

const meta = {
  title: "Terminal/Image previews",
  component: TerminalCatalogFixture,
  args: { area: "terminal", fixture: "image_preview_halfblocks" },
  argTypes: { area: { table: { disable: true } } },
  tags: ["tui-only"],
} satisfies Meta<typeof TerminalCatalogFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const HalfBlockPreview: Story = {
  args: { area: "terminal", fixture: "image_preview_halfblocks" },
  async play({ canvas }) {
    const frame = await canvas.findByLabelText("Terminal frame output");
    await expect(frame).toHaveTextContent("▀");
  },
};

export const ComposerAttachmentStrip: Story = {
  args: { area: "session", fixture: "composer-image-preview-strip" },
  async play({ canvas }) {
    const frame = await canvas.findByLabelText("Terminal frame output");
    await expect(frame).toHaveTextContent("#1");
    await expect(frame).toHaveTextContent("#2");
  },
};
