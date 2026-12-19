import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, userEvent } from "storybook/test";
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

const trendPayload = JSON.stringify({
  version: 1,
  type: "trend",
  title: "API Latency by Release",
  unit: "ms",
  note: "Interactive comparison across canary and stable cohorts.",
  labels: ["v1.0", "v1.1", "v1.2", "v1.3", "v1.4", "v1.5"],
  series: [
    { name: "p50", values: [24, 22, 20, 18, 17, 15] },
    { name: "p95", values: [88, 79, 72, 64, 58, 49] },
  ],
});

const diagramPayload = JSON.stringify({
  version: 1,
  type: "diagram",
  title: "Release Pipeline DAG",
  note: "Skip-layer edge allows docs-only fast-path.",
  nodes: [
    { id: "build", label: "Build", detail: "Compile release artifacts" },
    { id: "unit", label: "Unit Tests", detail: "Run parallel unit suites" },
    { id: "e2e", label: "E2E Tests", detail: "Run browser smoke checks" },
    { id: "ship", label: "Deploy", detail: "Promote verified image" },
  ],
  edges: [
    { from: "build", to: "unit" },
    { from: "build", to: "e2e" },
    { from: "unit", to: "ship" },
    { from: "e2e", to: "ship" },
    { from: "build", to: "ship", label: "fast-path" },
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

export const TrendChart: Story = {
  args: { raw: trendPayload },
  async play({ canvas }) {
    const chart = canvas.getByRole("img", { name: /API Latency by Release trend chart/i });
    await expect(chart).toBeVisible();
    await expect(canvas.getByText("24 ms")).toBeVisible();
    chart.focus();
    await userEvent.keyboard("{ArrowRight}");
    await expect(canvas.getByText("22 ms")).toBeVisible();
    const p95Btn = canvas.getByRole("button", { name: "p95" });
    await userEvent.click(p95Btn);
    await expect(p95Btn).toHaveAttribute("aria-pressed", "false");
    await userEvent.click(p95Btn);
    await expect(p95Btn).toHaveAttribute("aria-pressed", "true");
  },
};

export const DirectedDiagram: Story = {
  args: { raw: diagramPayload },
  async play({ canvas }) {
    await expect(
      canvas.getByRole("img", { name: "Release Pipeline DAG directed diagram" }),
    ).toBeVisible();
    await expect(canvas.getByText("fast-path")).toBeVisible();
    const buildNode = canvas.getByRole("button", { name: "Build" });
    await userEvent.click(buildNode);
    await expect(buildNode).toHaveAttribute("aria-pressed", "true");
    await expect(canvas.getByText("Compile release artifacts")).toBeVisible();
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
