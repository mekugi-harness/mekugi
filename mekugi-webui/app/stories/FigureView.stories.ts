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
  version: 3,
  type: "bar",
  title: "Future chart",
  items: [],
});

const meta = {
  title: "Visualizations/Core",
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
    await expect(canvas.getByRole("group", { name: "Build Duration by Target" })).toBeVisible();
    await expect(canvas.getByText("91 s")).toBeVisible();
  },
};

export const TrendChart: Story = {
  args: { raw: trendPayload },
  async play({ canvas }) {
    const chart = canvas.getByRole("slider", { name: /API Latency by Release trend chart/i });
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
      canvas.getByRole("group", { name: "Release Pipeline DAG directed diagram" }),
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
    await expect(canvas.getByText("Unsupported figure schema v3")).toBeVisible();
  },
};

export const MalformedFallback: Story = {
  args: { raw: "{not-json" },
  async play({ canvas }) {
    await expect(canvas.getByText("Figure unavailable")).toBeVisible();
    await expect(canvas.getByText("Figure unavailable (invalid payload)")).toBeVisible();
  },
};

function bar(values: number[]): Story {
  return {
    args: {
      raw: JSON.stringify({
        type: "bar",
        title: "Net change",
        items: values.map((value, i) => ({ label: ["Taipei", "Tokyo", "Seoul"][i], value })),
      }),
    },
    async play({ canvasElement }) {
      const rects = canvasElement.querySelectorAll("rect");
      await expect(rects).toHaveLength(values.length);
      for (const [i, v] of values.entries())
        await expect(rects[i].getBoundingClientRect().width === 0).toBe(v === 0);
    },
  };
}
export const BarMixedZero: Story = bar([0, 100]);
export const BarAllZero: Story = bar([0, 0]);
export const BarSigned: Story = bar([-100, 0, 0.1]);
export const TableLongCJK: Story = {
  args: {
    raw: JSON.stringify({
      type: "table",
      title: "集計",
      columns: ["地域", "件数"],
      rows: [
        ["東京都千代田区".repeat(10), 120],
        ["台北市", 0],
      ],
    }),
  },
};
function trend(values: number[], count = 1): Story {
  return {
    args: {
      raw: JSON.stringify({
        type: "trend",
        title: "Request duration",
        unit: "s",
        labels: values.map((_, i) => "Release " + (i + 1)),
        series: Array.from({ length: count }, (_, i) => ({
          name: "Host " + (i + 1),
          values: values.map((v) => v * (i + 1)),
        })),
      }),
    },
  };
}
export const TrendTinyValues: Story = trend([0.001, 0.002, 0.003]);
export const TrendSinglePoint: Story = trend([42]);
export const TrendEightSeries: Story = trend([3, 2, 4, 6, 5], 8);
export const TrendEqual: Story = trend([2, 2, 2]);
export const TrendNegative: Story = trend([-7, -4, -5]);
export const TrendLarge: Story = trend([1e100, 3e100, 2e100]);
const dag = JSON.parse(diagramPayload);
export const DiagramLongLabels: Story = {
  args: {
    raw: JSON.stringify({
      ...dag,
      nodes: [
        { ...dag.nodes[0], label: "正式環境向けのリリース成果物をコンパイルする" },
        ...dag.nodes.slice(1),
      ],
    }),
  },
  async play({ canvas }) {
    await document.fonts.ready;
    const node = canvas.getByRole("button", { name: /リリース成果物/ });
    await expect(node).toBeVisible();
    await expect(node.scrollWidth).toBeLessThanOrEqual(node.clientWidth);
    await expect(node.scrollHeight).toBeLessThanOrEqual(node.clientHeight);
  },
};
export const DiagramKeyboardSelected: Story = {
  args: { raw: diagramPayload, selectedNode: "unit" },
  async play({ canvas }) {
    const node = canvas.getByRole("button", { name: "Build" });
    node.focus();
    await userEvent.keyboard("{Enter}");
    await expect(node).toHaveFocus();
    await expect(node).toHaveAttribute("aria-pressed", "true");
    await expect(canvas.getByText("Compile release artifacts")).toBeVisible();
  },
};
export const DiagramParallelShortcuts: Story = {
  args: {
    raw: JSON.stringify({
      ...dag,
      edges: [...dag.edges, { from: "build", to: "ship", label: "hotfix" }],
    }),
  },
};

export const TableSortable: Story = {
  args: { raw: tablePayload },
  async play({ canvas }) {
    const buildHeader = canvas.getByRole("columnheader", { name: "Build" });
    const buildBtn = canvas.getByRole("button", { name: "Build" });
    await expect(buildHeader).toHaveAttribute("aria-sort", "none");

    await userEvent.click(buildBtn);
    await expect(buildHeader).toHaveAttribute("aria-sort", "ascending");
    let rows = canvas.getAllByRole("row");
    await expect(rows[1]).toHaveTextContent("linux-x64");

    await userEvent.click(buildBtn);
    await expect(buildHeader).toHaveAttribute("aria-sort", "descending");
    rows = canvas.getAllByRole("row");
    await expect(rows[1]).toHaveTextContent("windows-x64");

    await userEvent.click(buildBtn);
    await expect(buildHeader).toHaveAttribute("aria-sort", "none");
    rows = canvas.getAllByRole("row");
    await expect(rows[1]).toHaveTextContent("linux-x64");
  },
};

export const TableBare: Story = {
  args: { raw: tablePayload, bare: true },
  async play({ canvas }) {
    await expect(canvas.getByText("CI Build Matrix")).toBeVisible();
    await expect(canvas.queryByRole("toolbar", { name: "Figure actions" })).toBeNull();
  },
};

export const DiagramLightbox: Story = {
  args: { raw: diagramPayload },
  async play({ canvas, canvasElement }) {
    const expandBtn = canvas.getByRole("button", { name: "Expand figure" });
    await userEvent.click(expandBtn);
    const doc = canvasElement.ownerDocument;
    const dialog = doc.querySelector('[role="dialog"]');
    await expect(dialog).not.toBeNull();
    const closeBtn = doc.querySelector('[aria-label="Close dialog"]');
    await expect(closeBtn).not.toBeNull();
    await userEvent.click(closeBtn as HTMLElement);
    await expect(doc.querySelector('[role="dialog"]')).toBeNull();
  },
};
