import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import CoverageSessionFixture from "./CoverageSessionFixture.svelte";

const meta = {
  title: "Coverage/Session metrics",
  component: CoverageSessionFixture,
  argTypes: {
    state: {
      control: "select",
      options: ["complete", "partial", "no-metrics", "failure", "feature-error"],
    },
  },
} satisfies Meta<typeof CoverageSessionFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const CompleteMetrics: Story = {
  async play({ canvas }) {
    await expect(canvas.getByText("Cached input tokens", { exact: true })).toBeVisible();
    await expect(await canvas.findByText("Provider requests")).toBeVisible();
  },
};
export const PartialMetrics: Story = {
  args: { state: "partial" },
  async play({ canvas }) {
    await expect(canvas.getByText(/~29.1k of 128.0k/i)).toBeVisible();
  },
};
export const NoUsageReported: Story = {
  args: { state: "no-metrics" },
  async play({ canvas }) {
    await expect(canvas.getByRole("heading", { name: "Session details" })).toBeVisible();
    await expect(canvas.queryByText("Input tokens", { exact: true })).not.toBeInTheDocument();
  },
};
export const FailedSession: Story = {
  args: { state: "failure" },
  async play({ canvas }) {
    await expect(canvas.getByText(/disconnected before this turn finished/)).toBeVisible();
  },
};
export const FeatureCounts: Story = {
  async play({ canvas, userEvent }) {
    await userEvent.click(canvas.getByText("Features", { exact: true }));
    await expect(await canvas.findByRole("columnheader", { name: "Descendants" })).toBeVisible();
    await expect(canvas.getByRole("row", { name: "Saved bytes 240 0" })).toBeVisible();
    for (const name of [
      "mcat 4 0",
      "utils.replaceText 0 2",
      "cd 1 0",
      "repair 0 1",
      "title 0 1",
      "Badge 2 1",
    ]) {
      await expect(canvas.getByRole("row", { name })).toBeVisible();
    }
  },
};
export const FeatureReadFailed: Story = {
  args: { state: "feature-error" },
  async play({ canvas, userEvent }) {
    await userEvent.click(canvas.getByText("Features", { exact: true }));
    await expect(
      await canvas.findByText(/Could not load features: Feature counts are unavailable/),
    ).toBeVisible();
  },
};
