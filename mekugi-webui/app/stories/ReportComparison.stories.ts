import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import FigureComparison from "./FigureComparison.svelte";

const architectureReport = {
  version: 2,
  type: "report",
  title: "Tracing the upload",
  blocks: [
    {
      type: "diagram",
      title: "Audio pipeline",
      nodes: [
        { id: "a", label: "Recorder" },
        { id: "b", label: "Decoder" },
        { id: "c", label: "Archive" },
      ],
      edges: [
        { from: "a", to: "b" },
        { from: "b", to: "c" },
      ],
    },
    {
      type: "steps",
      title: "Reproduce the delay",
      items: [
        { title: "Capture a sample", text: "Record ten seconds of speech." },
        { title: "Measure decoding", code: "time decode sample.wav" },
      ],
    },
  ],
};

const benchmarkReport = {
  version: 2,
  type: "report",
  title: "Decoder benchmark",
  blocks: [
    {
      type: "status",
      title: "Verification",
      layout: "inline",
      aggregate: "passed",
      counts: {
        total: 1,
        passed: 1,
        failed: 0,
        blocked: 0,
        running: 0,
        pending: 0,
        skipped: 0,
        cancelled: 0,
        unknown: 0,
      },
      items: [{ label: "Linux build", state: "passed" }],
    },
    {
      type: "metrics",
      title: "Change from baseline",
      layout: "strip",
      items: [
        {
          label: "Latency",
          value: -24,
          unit: "%",
          delta: true,
          better: "lower",
          interpretation: "favorable",
        },
        {
          label: "Memory",
          value: -7,
          unit: "%",
          delta: true,
          better: "lower",
          interpretation: "favorable",
        },
        {
          label: "Throughput",
          value: 18,
          unit: "%",
          delta: true,
          better: "higher",
          interpretation: "favorable",
        },
      ],
    },
    {
      type: "bar",
      title: "Time per clip",
      unit: "ms",
      items: [
        { label: "Before", value: 100, interpretation: "neutral" },
        { label: "After", value: 76, interpretation: "neutral" },
      ],
    },
    {
      type: "trend",
      title: "Warm runs",
      labels: ["A", "B", "C"],
      series: [{ name: "ms", values: [78, 76, 75] }],
    },
  ],
};

const comparisonReport = {
  version: 2,
  type: "report",
  title: "Transcription models",
  blocks: [
    {
      type: "text",
      text: "Studio handles overlapping voices better. Pocket needs less disk space.",
    },
    {
      type: "bar",
      title: "Word error rate",
      unit: "%",
      items: [
        { label: "Studio", value: 5.8, interpretation: "neutral" },
        { label: "Pocket", value: 9.4, interpretation: "neutral" },
      ],
    },
    {
      type: "ratings",
      title: "Listening tests",
      criteria: ["Speech", "Overlap"],
      max: 5,
      items: [
        { label: "Pocket", scores: [4, 2] },
        { label: "Studio", scores: [5, 4] },
      ],
    },
    {
      type: "table",
      title: "Storage",
      columns: ["Model", "Size"],
      rows: [
        ["Pocket", "1 GB"],
        ["Studio", "3 GB"],
      ],
    },
  ],
};

const prReport = {
  version: 2,
  type: "report",
  title: "Release review",
  blocks: [
    { type: "text", text: "The patch passed validation. Merge after the release freeze." },
    {
      type: "pr",
      title: "Cache parsed headers",
      repo: "studio/audio",
      number: 42,
      url: "https://github.com/studio/audio/pull/42",
      state: "open",
      review: "approved",
      observedAt: 1797678000,
      checkCounts: {
        total: 1,
        passed: 1,
        failed: 0,
        blocked: 0,
        running: 0,
        pending: 0,
        skipped: 0,
        cancelled: 0,
        unknown: 0,
      },
      checks: [{ label: "Linux build", state: "passed" }],
    },
    {
      type: "status",
      title: "Verification",
      layout: "inline",
      aggregate: "passed",
      counts: {
        total: 1,
        passed: 1,
        failed: 0,
        blocked: 0,
        running: 0,
        pending: 0,
        skipped: 0,
        cancelled: 0,
        unknown: 0,
      },
      items: [{ label: "Linux build", state: "passed" }],
    },
  ],
};

const recommendationsReport = {
  version: 2,
  type: "report",
  title: "Recording interviews",
  blocks: [
    { type: "heading", text: "For field work" },
    {
      type: "text",
      text: "Choose Field Notes for offline recording. Use Mixer for a second microphone.",
    },
    {
      type: "cards",
      title: "Recording apps",
      layout: "list",
      items: [
        {
          title: "Field Notes",
          headline: "Free",
          metadata: ["Linux", "macOS"],
          description: "Mark moments and export individual clips.",
          links: [{ label: "Manual", url: "https://example.org/manual" }],
        },
        {
          title: "Mixer",
          headline: "$12",
          description: "Keep both speakers on separate tracks.",
        },
        { title: "Clip Log", headline: "Free", description: "Search transcripts by speaker." },
        {
          title: "Sound Desk",
          headline: "$18",
          description: "Remove background noise before export.",
        },
      ],
    },
  ],
};

const timelineReport = {
  version: 2,
  type: "report",
  title: "Release decision",
  blocks: [
    {
      type: "timeline",
      title: "Build and review",
      axis: { kind: "number", label: "Elapsed", min: 0, max: 10, unit: "min" },
      lanes: [
        { label: "Build", spans: [{ start: 0, end: 6, state: "passed" }] },
        {
          label: "Review",
          spans: [
            { start: 2, end: 6, state: "blocked" },
            { start: 6, end: 9, state: "passed" },
          ],
        },
      ],
      markers: [{ at: 9, label: "Approved" }],
    },
    { type: "text", text: "Review waited four minutes for the build." },
  ],
};

const meta = {
  title: "Client comparison/Rich reports",
  component: FigureComparison,
  args: {
    title: "Architecture investigation",
    label: "Rich report · same payload",
    group: "activity",
    fixture: "native-figure-report-architecture",
    figure: architectureReport,
  },
  tags: ["paired"],
  argTypes: {
    fixture: { table: { disable: true } },
    group: { table: { disable: true } },
  },
} satisfies Meta<typeof FigureComparison>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Architecture: Story = {
  async play({ canvas }) {
    await expect(canvas.getByText("Tracing the upload")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "Audio pipeline",
    );
  },
};

export const Benchmark: Story = {
  args: {
    title: "Benchmark report",
    fixture: "native-figure-report-benchmark",
    figure: benchmarkReport,
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Decoder benchmark")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "Change from baseline",
    );
  },
};

export const ModelComparison: Story = {
  args: {
    title: "Model comparison report",
    fixture: "native-figure-report-comparison",
    figure: comparisonReport,
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Transcription models")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "Word error rate",
    );
  },
};

export const CIAndPR: Story = {
  args: {
    title: "CI and PR report",
    fixture: "native-figure-report-pr",
    figure: prReport,
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Release review")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "studio/audio #42",
    );
  },
};

export const Recommendations: Story = {
  args: {
    title: "Recommendations report",
    fixture: "native-figure-report-recommendations",
    figure: recommendationsReport,
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Recording interviews")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "Field Notes",
    );
  },
};

export const DecisionTimeline: Story = {
  args: {
    title: "Decision timeline report",
    fixture: "native-figure-report-timeline",
    figure: timelineReport,
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Release decision")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "Approved",
    );
  },
};
