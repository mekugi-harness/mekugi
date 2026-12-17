import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import CoverageImageFixture from "./CoverageImageFixture.svelte";

const meta = {
  title: "Coverage/Attached images",
  component: CoverageImageFixture,
  args: { state: "ready" },
  argTypes: { state: { control: "select", options: ["ready", "loading", "missing", "invalid"] } },
} satisfies Meta<typeof CoverageImageFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const ImageReady: Story = {
  async play({ canvas }) {
    canvas.getByRole("figure").scrollIntoView({ block: "nearest" });
    await expect(await canvas.findByRole("img", { name: "Attached image preview" })).toBeVisible();
    await expect(canvas.getByRole("link", { name: "Open Attached image preview" })).toBeVisible();
  },
};
export const ThumbnailReady: Story = {
  args: { small: true },
  async play({ canvas }) {
    canvas.getByRole("figure").scrollIntoView({ block: "nearest" });
    await expect(
      await canvas.findByRole("img", { name: "Attached image preview" }),
    ).toHaveAttribute("width", "176");
  },
};
export const ImageLoading: Story = {
  args: { state: "loading" },
  async play({ canvas }) {
    await expect(canvas.getByRole("status")).toHaveTextContent("Loading image 1");
  },
};
export const ImageNotRetained: Story = {
  args: { state: "missing" },
  async play({ canvas }) {
    await expect(await canvas.findByText("This attached image was not retained.")).toBeVisible();
  },
};
export const ImageCannotDecode: Story = {
  args: { state: "invalid" },
  async play({ canvas }) {
    await expect(await canvas.findByText("Image could not be decoded.")).toBeVisible();
  },
};
