import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import FigureComparison from "./FigureComparison.svelte";

const tableFigure = {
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
};

const barFigure = {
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
};

const trendFigure = {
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
};

const diagramFigure = {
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
};

const meta = {
  title: "Client comparison/Inline figures",
  component: FigureComparison,
  args: {
    title: "CI Build Matrix",
    figure: tableFigure,
    group: "session",
    fixture: "native-inline-figure-table",
  },
  tags: ["paired"],
  argTypes: {
    fixture: { table: { disable: true } },
    group: { table: { disable: true } },
  },
} satisfies Meta<typeof FigureComparison>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Table: Story = {
  async play({ canvas }) {
    await expect(canvas.getByRole("columnheader", { name: "Target" })).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "linux-x64",
    );
  },
};

export const Bar: Story = {
  args: {
    title: "Build Duration by Target",
    figure: barFigure,
    group: "session",
    fixture: "native-inline-figure-bar",
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("group", { name: "Build Duration by Target" })).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "windows-x64",
    );
  },
};

export const Trend: Story = {
  args: {
    title: "API Latency by Release",
    figure: trendFigure,
    group: "session",
    fixture: "native-inline-figure-trend",
  },
  async play({ canvas }) {
    await expect(
      canvas.getByRole("slider", { name: /API Latency by Release trend chart/i }),
    ).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent("p95");
  },
};

export const Diagram: Story = {
  args: {
    title: "Release Pipeline DAG",
    figure: diagramFigure,
    group: "session",
    fixture: "native-inline-figure-diagram",
  },
  async play({ canvas }) {
    await expect(
      canvas.getByRole("group", { name: "Release Pipeline DAG directed diagram" }),
    ).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "fast-path",
    );
  },
};

export const MetricsStrip: Story = {
  args: {
    title: "Measurements: metrics strip",
    group: "activity",
    fixture: "native-figure-measurements-metrics-strip",
    figure: {
      version: 2,
      type: "metrics",
      title: "Run totals",
      layout: "strip",
      items: [
        { label: "Tokens", value: 150, interpretation: "neutral" },
        { label: "Time", value: 24, unit: "ms", interpretation: "neutral" },
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Run totals")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent("Tokens");
  },
};

export const GroupedBar: Story = {
  args: {
    title: "Measurements: grouped bar",
    group: "activity",
    fixture: "native-figure-measurements-bars-grouped",
    figure: {
      version: 2,
      type: "bar",
      title: "Models",
      labels: ["Q4", "Q8"],
      series: [
        {
          name: "Small",
          values: [600, 900],
          display: ["600 MB", "900 MB"],
          interpretations: ["neutral", "neutral"],
        },
        {
          name: "Large",
          values: [1200, 1800],
          display: ["1.2 GB", "1.8 GB"],
          interpretations: ["neutral", "neutral"],
        },
      ],
      unit: "MB",
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Models")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent("1.8 GB");
  },
};

export const RatingsMatrix: Story = {
  args: {
    title: "Measurements: ratings matrix",
    group: "activity",
    fixture: "native-figure-measurements-ratings-matrix",
    figure: {
      version: 2,
      type: "ratings",
      title: "Applications",
      criteria: ["Speed", "Cost"],
      max: 5,
      items: [
        { label: "Studio", scores: [4, 3] },
        { label: "編輯器", scores: [5, 2] },
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Applications")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent("編輯器");
  },
};

export const CardsComparison: Story = {
  args: {
    title: "Cards: model comparison",
    group: "activity",
    fixture: "native-figure-cards-model-comparison",
    figure: {
      version: 2,
      type: "cards",
      title: "Transcription models",
      layout: "compare",
      items: ["Pocket", "Studio", "Archive"].map((title, i) => ({
        title,
        headline: ["1 GB", "3 GB", "6 GB"][i],
        metadata: ["Memory required"],
        facts: [
          { label: "Best for", value: ["Quick notes", "Interviews", "Long sessions"][i] },
          { label: "Languages", value: ["English", "12 languages", "48 languages"][i] },
        ],
      })),
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Transcription models")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "Archive",
    );
  },
};

export const StatusCIFailed: Story = {
  args: {
    title: "Status: CI failed",
    group: "activity",
    fixture: "native-figure-status-ci-failed",
    figure: {
      version: 2,
      type: "status",
      title: "Release",
      layout: "summary",
      aggregate: "failed",
      meta: ["Attempt 2", "a605073"],
      links: [{ label: "Run", url: "https://example.org/ci/42" }],
      counts: {
        total: 3,
        passed: 1,
        failed: 1,
        blocked: 1,
        running: 0,
        pending: 0,
        skipped: 0,
        cancelled: 0,
        unknown: 0,
      },
      items: [
        { label: "Build", state: "passed" },
        { label: "Tests", state: "failed", detail: "Timeout after 30s" },
        { label: "Publish", state: "blocked" },
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Timeout after 30s")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "Timeout after 30s",
    );
  },
};

export const StatusTypedTable: Story = {
  args: {
    title: "Status: typed table",
    group: "activity",
    fixture: "native-figure-status-typed-table",
    figure: {
      version: 2,
      type: "table",
      title: "CI matrix",
      columns: ["Job", "Result", "Change", "Logs"],
      rows: [
        [
          { kind: "badge", label: "Linux" },
          { kind: "status", state: "passed" },
          {
            kind: "value",
            value: -9,
            unit: "s",
            delta: true,
            better: "lower",
            interpretation: "favorable",
          },
          { kind: "link", label: "Run", url: "https://example.org/42" },
        ],
        ["macOS", { kind: "status", state: "running" }, 0, null],
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("CI matrix")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent("Linux");
  },
};

export const StatusVerification: Story = {
  args: {
    title: "Status: verification checklist",
    group: "activity",
    fixture: "native-figure-status-verification",
    figure: {
      version: 2,
      type: "status",
      title: "Verification",
      layout: "list",
      aggregate: "cancelled",
      counts: {
        total: 4,
        passed: 1,
        failed: 0,
        blocked: 0,
        running: 0,
        pending: 0,
        skipped: 1,
        cancelled: 1,
        unknown: 1,
      },
      items: [
        { label: "Build", state: "passed" },
        { label: "Signing", state: "unknown" },
        { label: "macOS", state: "cancelled" },
        { label: "Upload", state: "skipped" },
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Verification")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "Signing",
    );
  },
};

export const DiagramArchitecture: Story = {
  args: {
    title: "Diagram: event architecture",
    group: "activity",
    fixture: "native-figure-diagram-architecture-merge-76",
    figure: {
      version: 2,
      type: "diagram",
      title: "Event architecture",
      direction: "right",
      nodes: [
        { id: "queue", label: "Queue" },
        { id: "webhook", label: "Webhook" },
        { id: "store", label: "Store", detail: "Deduplicate incoming events", tone: "accent" },
      ],
      edges: [
        { from: "queue", to: "store", label: "batch" },
        { from: "webhook", to: "store", label: "live" },
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Event architecture")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "Webhook",
    );
  },
};

export const StepsCommand: Story = {
  args: {
    title: "Steps: command transformation",
    group: "activity",
    fixture: "native-figure-steps-command-transformation",
    figure: {
      version: 2,
      type: "steps",
      title: "Command order",
      items: [
        { title: "Original", code: "git status" },
        {
          title: "Add a directory",
          code: "git status -C src",
          diagnostic: "unknown switch 'C'",
          tone: "error",
        },
        { title: "Move the flag before the subcommand", code: "git -C src status" },
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Command order")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "unknown switch 'C'",
    );
  },
};

export const PROpen: Story = {
  args: {
    title: "PR: open snapshot card",
    group: "activity",
    fixture: "native-figure-pr-open",
    figure: {
      version: 2,
      type: "pr",
      title: "Keep retries within the request deadline",
      repo: "orbit/client",
      number: 42,
      url: "https://github.com/orbit/client/pull/42",
      state: "open",
      author: "sam",
      head: "fix/deadline",
      base: "main",
      commit: "ab12cde",
      observedAt: 1767225600,
      review: "approved",
      unresolved: 0,
      changes: { files: 2, additions: 16, deletions: 0, commits: 1 },
      checkCounts: {
        total: 2,
        passed: 2,
        failed: 0,
        blocked: 0,
        running: 0,
        pending: 0,
        cancelled: 0,
        unknown: 0,
        skipped: 0,
      },
      checks: [
        { label: "Build", state: "passed" },
        { label: "Integration tests", state: "passed" },
      ],
      links: [
        { label: "View changed files", url: "https://github.com/orbit/client/pull/42/files" },
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Keep retries within the request deadline")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent(
      "orbit/client #42",
    );
  },
};

export const TimelineConcurrent: Story = {
  args: {
    title: "Timeline: concurrent builds",
    group: "activity",
    fixture: "native-figure-timeline-concurrent",
    figure: {
      version: 2,
      type: "timeline",
      title: "Parallel builds",
      axis: { label: "Build", kind: "epoch_seconds", min: 1704067200, max: 1704067260 },
      lanes: [
        { label: "Linux", spans: [{ start: 1704067200, end: 1704067230, state: "running" }] },
        { label: "macOS", spans: [{ start: 1704067210, end: 1704067260, state: "running" }] },
      ],
    },
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Parallel builds")).toBeVisible();
    await expect(await canvas.findByLabelText("Terminal frame output")).toHaveTextContent("macOS");
  },
};
