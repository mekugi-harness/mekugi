import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, waitFor, within } from "storybook/test";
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
  async play({ canvas, canvasElement, userEvent }) {
    canvas.getByRole("figure").scrollIntoView({ block: "nearest" });
    await expect(await canvas.findByRole("img", { name: "Attached image preview" })).toBeVisible();
    const open = canvas.getByRole("button", { name: "Open Attached image preview" });
    await userEvent.click(open);
    const page = within(canvasElement.ownerDocument.body);
    await expect(await page.findByRole("dialog")).toBeVisible();
    await userEvent.keyboard("{Escape}");
    await expect(open).toHaveFocus();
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

const scratch = "/tmp/mekugi-session-example";
export const TranscriptScreenshots: Story = {
  args: {
    markdown: [
      "### HiDPIVsLegacy",
      `![HiDPI versus legacy](${scratch}/hidpi-vs-legacy.png)`,
      "### NativeHiDPI",
      `![Native HiDPI preview](${scratch}/native-hidpi.png)`,
      "### ComposerNativeThumbnails",
      `![Composer thumbnails](${scratch}/composer-thumbnails.png)`,
      `[View layout](file://${scratch}/layout.png)`,
      `[Open screenshot](${scratch}/native-hidpi.png)`,
      "![Original](https://example.com/picture.png?a=1&b=2)",
      "![Expired](missing.png)",
    ].join("\n\n"),
  },
  async play({ canvas, canvasElement, userEvent }) {
    for (const name of [
      "HiDPI versus legacy",
      "Native HiDPI preview",
      "Composer thumbnails",
      "View layout",
      "Original",
    ]) {
      const image = await canvas.findByRole("img", { name });
      await (image as HTMLImageElement).decode();
      await expect(image).toBeVisible();
      await expect(image.getAttribute("src")).toMatch(/^blob:/);
    }
    await expect(canvas.getByRole("link", { name: "Original" })).toHaveAttribute(
      "href",
      "https://example.com/picture.png?a=1&b=2",
    );
    await expect(await canvas.findByText("Image unavailable · Expired")).toBeVisible();
    const page = within(canvasElement.ownerDocument.body);
    for (const trigger of [
      canvas.getByRole("button", { name: "Open Native HiDPI preview" }),
      canvas.getByRole("link", { name: "Open screenshot" }),
    ]) {
      await userEvent.click(trigger);
      await expect(await page.findByRole("dialog")).toBeVisible();
      await userEvent.keyboard("{Escape}");
      await waitFor(() => expect(page.queryByRole("dialog")).toBeNull());
      await waitFor(() => expect(trigger).toHaveFocus());
      await expect(getComputedStyle(trigger).outlineStyle).toBe("none");
      await expect(getComputedStyle(trigger).boxShadow).toBe("none");
    }
  },
};

export const TranscriptVideos: Story = {
  args: {
    markdown: [
      "Here is the recorded preview:",
      "![Preview](demo.webm)",
      "[Open recording](demo.webm)",
      "![Expired](missing.mp4)",
    ].join("\n\n"),
  },
  async play({ canvas, canvasElement, userEvent }) {
    const player = (await canvas.findByLabelText("Preview", {
      selector: "video",
    })) as HTMLVideoElement;
    await waitFor(() => expect(player.videoWidth).toBe(320));
    await expect(player.controls).toBe(true);
    await expect(player.paused).toBe(true);
    await expect(player.src).toMatch(/^blob:/);
    await expect(await canvas.findByText("Video unavailable · Expired")).toBeVisible();
    const trigger = canvas.getByRole("link", { name: "Open recording" });
    await userEvent.click(trigger);
    const dialog = await within(canvasElement.ownerDocument.body).findByRole("dialog");
    await waitFor(() => expect(dialog.querySelector("video")?.videoWidth).toBe(320));
    await userEvent.keyboard("{Escape}");
    await waitFor(() => expect(trigger).toHaveFocus());
  },
};
