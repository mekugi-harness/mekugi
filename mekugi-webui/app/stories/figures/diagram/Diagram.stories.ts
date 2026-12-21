import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, userEvent } from "storybook/test";
import FigureView from "../../../src/lib/FigureView.svelte";
import type { Graph } from "../../../src/lib/figures/diagram/model";

const meta = {
  title: "Visualizations/Diagram",
  component: FigureView,
  parameters: { layout: "padded" },
} satisfies Meta<typeof FigureView>;
export default meta;
type Story = StoryObj<typeof meta>;

function diagram(
  title: string,
  labels: (string | Omit<Graph["nodes"][number], "id">)[],
  links: [number, number, string?, ("solid" | "dashed")?][],
  direction: Graph["direction"] = "auto",
) {
  return {
    raw: JSON.stringify({
      type: "diagram",
      version: 1,
      title,
      direction,
      nodes: labels.map((item, id) => ({
        id: String(id),
        ...(typeof item === "string" ? { label: item } : item),
      })),
      edges: links.map(([a, b, label, style]) => ({
        from: String(a),
        to: String(b),
        label,
        style,
      })),
    }),
  };
}
export const VoiceWorkflow: Story = {
  args: diagram(
    "Voice transcription",
    [
      "Record audio",
      { label: "Detect language", detail: "Identify the primary language", tone: "accent" },
      "Transcribe",
      { label: "Save transcript", tone: "positive", role: "outcome" },
    ],
    [
      [0, 1],
      [1, 2],
      [2, 3],
    ],
  ),
  async play({ canvas }) {
    const node = canvas.getByRole("button", { name: "Detect language" });
    node.focus();
    await userEvent.keyboard("{Enter}");
    await expect(node).toHaveFocus();
    await expect(canvas.getByText("Incoming: Record audio")).toBeVisible();
    await expect(canvas.getByText("Outgoing: Transcribe")).toBeVisible();
  },
};
export const EventArchitecture: Story = {
  args: diagram(
    "Order events",
    ["Checkout", "Subscriptions", { label: "Event bus", tone: "accent" }, "Billing", "Warehouse"],
    [
      [0, 2, "purchase"],
      [1, 2, "renewal"],
      [2, 3],
      [2, 4],
    ],
    "right",
  ),
};
export const DecisionAdjudication: Story = {
  args: diagram(
    "Release review",
    [
      "Security review",
      "QA report",
      { label: "All checks passed?", role: "decision", tone: "accent" },
      { label: "Release", role: "outcome", tone: "positive" },
      { label: "Request changes", role: "outcome", tone: "warning" },
    ],
    [
      [0, 2],
      [1, 2],
      [2, 3, "Yes"],
      [2, 4, "No", "dashed"],
    ],
  ),
};
export const VerticalFanOut: Story = {
  args: diagram(
    "Publish updates",
    ["Publish", "Email", "Push", "SMS"],
    [
      [0, 1],
      [0, 2],
      [0, 3],
    ],
    "down",
  ),
};
export const VerticalMerge: Story = {
  args: diagram(
    "Collect feedback",
    ["Email", "Chat", "Forum", "Inbox"],
    [
      [0, 3],
      [1, 3],
      [2, 3],
    ],
    "down",
  ),
};
export const LongBilingualNodes: Story = {
  args: diagram(
    "Transcript review",
    [
      "語音轉錄與翻譯\nTranscribe and translate the customer support recording",
      "由人工核對專有名詞與技術術語，確認最終版本\nReview terminology 👩‍💻",
    ],
    [[0, 1, "逐字稿與翻譯目錄\nTranscript and glossary"]],
  ),
};
export const ParallelSkipEdges: Story = {
  args: diagram(
    "Deployment paths",
    ["Build", "Test", "Stage", "Deploy"],
    [
      [0, 1],
      [1, 2],
      [2, 3],
      [0, 3, "Hotfix", "dashed"],
      [0, 3, "Docs"],
      [1, 3, "Manual", "dashed"],
      [0, 2, "Preview"],
    ],
  ),
};
export const DenseDAG: Story = {
  args: diagram(
    "Regional replication",
    Array.from({ length: 24 }, (_, i) => "Replica " + (i + 1)),
    Array.from({ length: 40 }, (_, i) => [
      Math.floor(i / 2),
      Math.floor(i / 2) + 4 + (i % 2 && i < 38 ? 1 : 0),
    ]),
  ),
  async play({ canvas }) {
    const expand = canvas.getByRole("button", { name: "Expand diagram" });
    await userEvent.click(expand);
    await expect(expand).toHaveAttribute("aria-expanded", "true");
    await userEvent.click(canvas.getByRole("button", { name: "Replica 1" }));
    await expect(canvas.getByText("Outgoing: Replica 5, Replica 6")).toBeVisible();
  },
};
