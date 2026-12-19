import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import FigureView from "../src/lib/FigureView.svelte";

const tablePayload = JSON.stringify({
  version: 1,
  type: "table",
  title: "CI Build Matrix",
  unit: "s",
  note: "Median duration across the last 10 runs on main.",
  columns: ["Target", "Build", "Test", "Cache Hit"],
  rows: [
    ["linux-x64", 42, 18, true],
    ["macos-arm64", 58, 24, true],
    ["windows-x64", 91, 37, false],
  ],
});

const barPayload = JSON.stringify({
  version: 1,
  type: "bar",
  title: "Build Duration by Target",
  unit: "s",
  note: "Lower is better; measured on cold workspace checkout.",
  items: [
    { label: "linux-x64", value: 42 },
    { label: "macos-arm64", value: 58 },
    { label: "windows-x64", value: 91 },
    { label: "wasm32-wasi", value: 19 },
  ],
});

const futureVersionPayload = JSON.stringify({
  version: 2,
  type: "bar",
  title: "Future chart",
  items: [],
});

const meta = {
  title: "Conversation/Figure",
  component: FigureView,
  parameters: { layout: "padded" },
} satisfies Meta<typeof FigureView>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Table: Story = {
  args: { raw: tablePayload },
  async play({ canvas }) {
    await expect(canvas.getByText("CI Build Matrix")).toBeVisible();
    await expect(canvas.getByRole("columnheader", { name: "Target" })).toBeVisible();
    await expect(canvas.getByRole("cell", { name: "linux-x64" })).toBeVisible();
  },
};

export const BarChart: Story = {
  args: { raw: barPayload },
  async play({ canvas }) {
    await expect(canvas.getByRole("img", { name: "Build Duration by Target" })).toBeVisible();
    await expect(canvas.getByText("91 s")).toBeVisible();
  },
};

export const Fallback: Story = {
  args: { raw: futureVersionPayload },
  async play({ canvas }) {
    await expect(canvas.getByText("Figure: Future chart")).toBeVisible();
    await expect(canvas.getByText("Unsupported figure schema v2")).toBeVisible();
  },
};

export const MalformedFallback: Story = {
  args: { raw: "{not-json" },
  async play({ canvas }) {
    await expect(canvas.getByText("Figure unavailable")).toBeVisible();
    await expect(canvas.getByText("Figure unavailable (invalid payload)")).toBeVisible();
  },
};
