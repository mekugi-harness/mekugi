import { itemToEntry } from "../../../src/lib/stream.svelte";
import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import Transcript from "../../../src/lib/Transcript.svelte";

const meta = {
  title: "Visualizations/Reports",
  component: Transcript,
  args: { onselect: fn(), entries: [] },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;

function story(report: object, expected: string[]): Story {
  const item = {
    type: "functionCallOutput",
    namespace: "functions",
    name: "figure",
    id: "code-mode-figure:report:0",
    output: JSON.stringify(report),
  } as const;
  const entry = itemToEntry(item, 1, 1, "results");
  if (!entry) throw Error("Missing report entry");
  return {
    args: { entries: [entry] },
    async play({ canvasElement }) {
      for (const label of expected) await expect(canvasElement).toHaveTextContent(label);
      await expect(canvasElement).not.toHaveTextContent("Figure unavailable (invalid payload)");
    },
  };
}
export const ArchitectureInvestigationReport: Story = story(
  {
    blocks: [
      {
        edges: [
          { from: "a", to: "b" },
          { from: "b", to: "c" },
        ],
        nodes: [
          { id: "a", label: "Recorder" },
          { id: "b", label: "Decoder" },
          { id: "c", label: "Archive" },
        ],
        title: "Audio pipeline",
        type: "diagram",
      },
      {
        items: [
          { text: "Record ten seconds of speech.", title: "Capture a sample" },
          { code: "time decode sample.wav", title: "Measure decoding" },
        ],
        title: "Reproduce the delay",
        type: "steps",
      },
    ],
    title: "Tracing the upload",
    type: "report",
    version: 2,
  },
  ["Tracing the upload", "Audio pipeline", "Reproduce the delay", "time decode sample.wav"],
);
export const BenchmarkResultReport: Story = story(
  {
    blocks: [
      {
        aggregate: "passed",
        counts: {
          blocked: 0,
          cancelled: 0,
          failed: 0,
          passed: 1,
          pending: 0,
          running: 0,
          skipped: 0,
          total: 1,
          unknown: 0,
        },
        items: [{ label: "Linux build", state: "passed" }],
        layout: "inline",
        title: "Verification",
        type: "status",
      },
      {
        items: [
          {
            better: "lower",
            delta: true,
            interpretation: "favorable",
            label: "Latency",
            unit: "%",
            value: -24,
          },
          {
            better: "lower",
            delta: true,
            interpretation: "favorable",
            label: "Memory",
            unit: "%",
            value: -7,
          },
          {
            better: "higher",
            delta: true,
            interpretation: "favorable",
            label: "Throughput",
            unit: "%",
            value: 18,
          },
        ],
        layout: "strip",
        title: "Change from baseline",
        type: "metrics",
      },
      {
        items: [
          { interpretation: "neutral", label: "Before", value: 100 },
          { interpretation: "neutral", label: "After", value: 76 },
        ],
        title: "Time per clip",
        type: "bar",
        unit: "ms",
      },
      {
        labels: ["A", "B", "C"],
        series: [{ name: "ms", values: [78, 76, 75] }],
        title: "Warm runs",
        type: "trend",
      },
    ],
    title: "Decoder benchmark",
    type: "report",
    version: 2,
  },
  [
    "Decoder benchmark",
    "Verification",
    "Change from baseline",
    "Time per clip",
    "Warm runs",
    "Throughput",
  ],
);
export const ModelComparisonReport: Story = story(
  {
    blocks: [
      {
        text: "Studio handles overlapping voices better. Pocket needs less disk space.",
        type: "text",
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
        criteria: ["Speech", "Overlap"],
        items: [
          { label: "Pocket", scores: [4, 2] },
          { label: "Studio", scores: [5, 4] },
        ],
        max: 5,
        title: "Listening tests",
        type: "ratings",
      },
      {
        columns: ["Model", "Size"],
        rows: [
          ["Pocket", "1 GB"],
          ["Studio", "3 GB"],
        ],
        title: "Storage",
        type: "table",
      },
    ],
    title: "Transcription models",
    type: "report",
    version: 2,
  },
  ["Transcription models", "Word error rate", "Listening tests", "Storage", "Pocket"],
);
export const RichReportMalformedChild: Story = story(
  {
    blocks: [
      { text: "First sample retained.", type: "text" },
      { title: "Nested", type: "report" },
      {
        columns: ["Model", "Size"],
        rows: [
          ["Pocket", "1 GB"],
          ["Studio", "3 GB"],
        ],
        title: "Storage",
        type: "table",
      },
    ],
    title: "Recovered results",
    type: "report",
    version: 2,
  },
  ["Recovered results", "Invalid report block", "Storage", "Studio"],
);
export const CIAndPRReport: Story = story(
  {
    blocks: [
      { text: "The patch passed validation. Merge after the release freeze.", type: "text" },
      {
        checkCounts: {
          blocked: 0,
          cancelled: 0,
          failed: 0,
          passed: 1,
          pending: 0,
          running: 0,
          skipped: 0,
          total: 1,
          unknown: 0,
        },
        checks: [{ label: "Linux build", state: "passed" }],
        number: 42,
        observedAt: 1797678000,
        repo: "studio/audio",
        review: "approved",
        state: "open",
        title: "Cache parsed headers",
        type: "pr",
        url: "https://github.com/studio/audio/pull/42",
      },
      {
        aggregate: "passed",
        counts: {
          blocked: 0,
          cancelled: 0,
          failed: 0,
          passed: 1,
          pending: 0,
          running: 0,
          skipped: 0,
          total: 1,
          unknown: 0,
        },
        items: [{ label: "Linux build", state: "passed" }],
        layout: "inline",
        title: "Verification",
        type: "status",
      },
    ],
    title: "Release review",
    type: "report",
    version: 2,
  },
  ["Release review", "Cache parsed headers", "Verification", "Linux build"],
);
export const ApplicationRecommendationsReport: Story = story(
  {
    blocks: [
      { text: "For field work", type: "heading" },
      {
        text: "Choose Field Notes for offline recording. Use Mixer for a second microphone.",
        type: "text",
      },
      {
        items: [
          {
            description: "Mark moments and export individual clips.",
            headline: "Free",
            links: [{ label: "Manual", url: "https://example.org/manual" }],
            metadata: ["Linux", "macOS"],
            title: "Field Notes",
          },
          {
            description: "Keep both speakers on separate tracks.",
            headline: "$12",
            title: "Mixer",
          },
          { title: "Clip Log", headline: "Free", description: "Search transcripts by speaker." },
          {
            title: "Sound Desk",
            headline: "$18",
            description: "Remove background noise before export.",
          },
        ],
        layout: "list",
        title: "Recording apps",
        type: "cards",
      },
    ],
    title: "Recording interviews",
    type: "report",
    version: 2,
  },
  ["Recording interviews", "Recording apps", "Sound Desk"],
);
export const RichReportReplay: Story = story(
  {
    blocks: [
      { text: "At approval", type: "heading" },
      {
        aggregate: "passed",
        counts: {
          blocked: 0,
          cancelled: 0,
          failed: 0,
          passed: 1,
          pending: 0,
          running: 0,
          skipped: 0,
          total: 1,
          unknown: 0,
        },
        items: [{ label: "Linux build", state: "passed" }],
        layout: "inline",
        title: "Verification",
        type: "status",
      },
      {
        items: [
          {
            better: "lower",
            delta: true,
            interpretation: "favorable",
            label: "Latency",
            unit: "%",
            value: -24,
          },
          {
            better: "lower",
            delta: true,
            interpretation: "favorable",
            label: "Memory",
            unit: "%",
            value: -7,
          },
          {
            better: "higher",
            delta: true,
            interpretation: "favorable",
            label: "Throughput",
            unit: "%",
            value: 18,
          },
        ],
        layout: "strip",
        title: "Change from baseline",
        type: "metrics",
      },
      {
        checkCounts: {
          blocked: 0,
          cancelled: 0,
          failed: 0,
          passed: 1,
          pending: 0,
          running: 0,
          skipped: 0,
          total: 1,
          unknown: 0,
        },
        checks: [{ label: "Linux build", state: "passed" }],
        number: 42,
        observedAt: 1797678000,
        repo: "studio/audio",
        review: "approved",
        state: "open",
        title: "Cache parsed headers",
        type: "pr",
        url: "https://github.com/studio/audio/pull/42",
      },
    ],
    title: "Saved release check",
    type: "report",
    version: 2,
  },
  [
    "Saved release check",
    "Verification",
    "Change from baseline",
    "Cache parsed headers",
    "Linux build",
  ],
);
export const DecisionTimelineReport: Story = story(
  {
    blocks: [
      {
        axis: { kind: "number", label: "Elapsed", max: 10, min: 0, unit: "min" },
        lanes: [
          { label: "Build", spans: [{ end: 6, start: 0, state: "passed" }] },
          {
            label: "Review",
            spans: [
              { end: 6, start: 2, state: "blocked" },
              { end: 9, start: 6, state: "passed" },
            ],
          },
        ],
        markers: [{ at: 9, label: "Approved" }],
        title: "Build and review",
        type: "timeline",
      },
      { text: "Review waited four minutes for the build.", type: "text" },
    ],
    title: "Release decision",
    type: "report",
    version: 2,
  },
  ["Release decision", "Build and review", "Approved"],
);
