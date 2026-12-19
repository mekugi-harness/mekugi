import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import Transcript from "../../../src/lib/Transcript.svelte";

const meta = {
  title: "Conversation/Figures/Shared",
  component: Transcript,
  args: { entries: [], onselect: fn() },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;
const entries = (data: object) => [
  { position: 1, seq: 1, turn: 1, text: "How did the latest build go?" },
  { position: 2, seq: 2, kind: "figure", text: JSON.stringify(data) },
];
const builds = {
  items: [
    { label: "Linux", value: 8 },
    { label: "macOS", value: 13 },
  ],
  sources: [
    { label: "Build logs", url: "https://example.org/ci/runs/42#build" },
    { label: "Runner specs", url: "https://example.org/runners" },
  ],
  title: "Build times",
  type: "bar",
  unit: "s",
  version: 2,
};
export const FigureShell: Story = {
  args: {
    entries: entries({
      version: 2,
      title: builds.title,
      type: "bar",
      items: builds.items,
      unit: "s",
      note: "Median of five runs.",
    }),
  },
};
export const FigureSources: Story = {
  args: { entries: entries(builds) },
  async play({ canvas }) {
    const source = canvas.getByRole("link", { name: "Build logs" });
    await expect(source).toHaveAttribute("href", builds.sources[0].url);
    await expect(source).toHaveAttribute("rel", "noopener noreferrer");
  },
};
export const FigureMalformed: Story = {
  args: {
    entries: entries({
      columns: ["Target"],
      rows: [[{ unexpected: true }]],
      title: "Test matrix",
      type: "table",
      version: 2,
    }),
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Invalid table figure data")).toBeVisible();
  },
};
export const UnsupportedV3: Story = {
  args: { entries: entries({ items: [], title: "Future chart", type: "bar", version: 3 }) },
  async play({ canvas }) {
    await expect(canvas.getByText("Unsupported figure schema v3")).toBeVisible();
  },
};
export const ReportExistingFigures: Story = {
  args: {
    entries: entries({
      blocks: [
        { columns: ["Passed"], rows: [[12]], title: "Tests", type: "table" },
        { items: [{ label: "Linux", value: 8 }], title: "Build", type: "bar" },
      ],
      title: "CI report",
      type: "report",
      version: 2,
    }),
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Linux")).toBeVisible();
    await expect(canvas.getByText("12")).toBeVisible();
  },
};
