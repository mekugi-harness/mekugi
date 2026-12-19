import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { fn } from "storybook/test";
import Transcript from "../../../src/lib/Transcript.svelte";
const meta = {
  title: "Conversation/Figures/Measurements",
  component: Transcript,
  args: { entries: [], onselect: fn() },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;
const entries = (data: object) => [
  { position: 1, seq: 1, turn: 1, text: "How do the results compare?" },
  { position: 2, seq: 2, kind: "figure", text: JSON.stringify(data) },
];
export const MetricsStrip: Story = {
  args: {
    entries: entries({
      title: "Change since last run",
      type: "metrics",
      version: 2,
      layout: "strip",
      better: "lower",
      delta: true,
      items: [
        { label: "Tokens", value: -18, unit: "%", interpretation: "favorable" },
        { label: "Cost", value: -6.1, unit: "%", interpretation: "favorable" },
        { label: "Latency", value: -12, unit: "%", interpretation: "favorable" },
      ],
    }),
  },
};
export const MetricsStorageComparison: Story = {
  args: {
    entries: entries({
      title: "Installed size",
      type: "metrics",
      version: 2,
      items: [
        {
          display: "1.2 GB",
          interpretation: "neutral",
          label: "Full",
          meter: { max: 1500 },
          value: 1200,
          detail: "Includes language packs",
        },
        {
          display: "600 MB",
          interpretation: "neutral",
          label: "Compact",
          meter: { max: 1500 },
          value: 600,
          detail: "Core weights only",
        },
      ],
      unit: "MB",
    }),
  },
};
export const MetricsLowerIsBetter: Story = {
  args: {
    entries: entries({
      title: "Resource changes",
      type: "metrics",
      version: 2,
      better: "lower",
      delta: true,
      items: [
        { interpretation: "favorable", label: "Cost", unit: "%", value: -6.1 },
        { interpretation: "unfavorable", label: "Time", unit: "%", value: 2 },
        { interpretation: "neutral", label: "Size", unit: "%", value: 0 },
      ],
    }),
  },
};
export const BarGroupedStorage: Story = {
  args: {
    entries: entries({
      title: "Model storage",
      type: "bar",
      version: 2,
      labels: ["Q4", "Q8"],
      series: [
        {
          display: ["600 MB", "900 MB"],
          interpretations: ["neutral", "neutral"],
          name: "Small",
          values: [600, 900],
        },
        {
          display: ["1.2 GB", "1.8 GB"],
          interpretations: ["neutral", "neutral"],
          name: "Large",
          values: [1200, 1800],
        },
      ],
      unit: "MB",
    }),
  },
};
export const BarSignedSavings: Story = {
  args: {
    entries: entries({
      title: "Resource changes",
      type: "bar",
      version: 2,
      better: "lower",
      delta: true,
      items: [
        { interpretation: "favorable", label: "Cost", unit: "%", value: -6.1 },
        { interpretation: "unfavorable", label: "Time", unit: "%", value: 2 },
        { interpretation: "neutral", label: "Size", unit: "%", value: 0 },
      ],
    }),
  },
};
export const RatingsApplicationMatrix: Story = {
  args: {
    entries: entries({
      title: "Editor ratings",
      type: "ratings",
      version: 2,
      criteria: ["Speed", "Ease of use", "Extensions", "Privacy", "Value"],
      max: 5,
      items: [
        { label: "Studio", scores: [5, 3, 5, 4, 2] },
        { label: "Draft", scores: [4, 4, 4, 4, 3] },
        { label: "Writer", scores: [3, 3, 3, 4, 4] },
        { label: "Canvas", scores: [5, 4, 2, 4, 5] },
        { label: "Notebook", scores: [4, 3, 5, 4, 2] },
        { label: "Desk", scores: [3, 4, 4, 4, 3] },
      ],
    }),
  },
};
export const RatingsMissingScores: Story = {
  args: {
    entries: entries({
      title: "Partial results",
      type: "ratings",
      version: 2,
      criteria: ["Speed", "Cost"],
      items: [{ label: "Studio", scores: [0, null] }],
      max: 5,
    }),
  },
};
