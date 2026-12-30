import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, waitFor } from "storybook/test";
import { itemToEntry } from "../src/lib/stream.svelte";
import Transcript from "../src/lib/Transcript.svelte";

const prompt = {
  position: 1,
  seq: 1,
  turn: 1,
  text: "Keep the thread list visible when the connection drops.",
};
const reply = {
  position: 2,
  seq: 2,
  kind: "final",
  text: "The sidebar now keeps the **last known threads** visible while the machine reconnects.\n\n- The current selection stays highlighted.\n- Offline threads can’t be opened until the connection returns.",
};
const meta = {
  title: "Conversation/Transcript",
  component: Transcript,
  args: { entries: [prompt, reply], onselect: fn() },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;

export const TitleChanges: Story = {
  args: {
    entries: [
      itemToEntry(
        { id: "first", type: "titleChange", from: null, to: "Restore drafts" },
        1,
        1,
        "turn",
      )!,
      itemToEntry(
        { id: "next", type: "titleChange", from: "Restore drafts", to: "Verify recovery" },
        2,
        1,
        "turn",
      )!,
    ],
  },
};

const lookup = {
  type: "mcpToolCall",
  server: "docs",
  tool: "lookup",
  environmentId: null,
  appContext: null,
  mcpAppUi: null,
  pluginId: null,
  readOnlyHint: true,
  arguments: { query: "stream" },
  durationMs: 42,
} as const;

export const McpOutput: Story = {
  args: {
    entries: [
      itemToEntry(
        {
          ...lookup,
          id: "found",
          startedAtMs: new Date(2026, 0, 1, 10, 30).getTime(),
          status: "completed",
          result: {
            content: [{ type: "text", text: '{"matches":3}' }],
            structuredContent: null,
            _meta: null,
          },
          error: null,
        },
        1,
        1,
        "turn",
      )!,
      itemToEntry(
        {
          ...lookup,
          id: "unavailable",
          startedAtMs: new Date(2026, 0, 1, 10, 31).getTime(),
          status: "failed",
          result: null,
          error: { message: "Connection refused\nService unavailable" },
        },
        2,
        1,
        "turn",
      )!,
    ],
  },
  async play({ canvas, userEvent }) {
    await expect(canvas.getByText(/Connection refused/)).toBeVisible();
    const output = canvas.getByRole("button", { name: "Output: 1 line" });
    await expect(output).toHaveAttribute("aria-expanded", "false");
    await userEvent.click(output);
    await expect(canvas.getByText(/matches/)).toBeVisible();
    await userEvent.click(output);
  },
};

export const Empty: Story = { args: { entries: [] } };
export const Exchange: Story = {
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Copy message" })).toBeVisible();
    const copyResponse = canvas.getByRole("button", { name: "Copy response" });
    await expect(copyResponse).toBeVisible();
    const lastItem = canvas.getByText(/Offline threads/).closest("li");
    await expect(lastItem?.contains(copyResponse)).toBe(true);
    await expect(canvas.queryByRole("button", { name: "Details" })).not.toBeInTheDocument();
  },
};
const start = new Date(2026, 11, 30, 6, 44).getTime();
export const MinuteTimestamps: Story = {
  args: {
    entries: [
      { ...prompt, observed: start },
      {
        position: 2,
        seq: 2,
        kind: "assistant",
        text: "Checking reconnect behavior.",
      },
      { ...reply, position: 3, seq: 3, observed: start + 20_000 },
      {
        ...prompt,
        position: 4,
        seq: 4,
        turn: 2,
        text: "Run the tests.",
        observed: start + 59_000,
      },
      {
        ...reply,
        position: 5,
        seq: 5,
        text: "All tests passed.",
        observed: start + 60_000,
      },
    ],
  },
  async play({ canvas, canvasElement }) {
    const rows = canvasElement.querySelectorAll("[data-entry]");
    await expect(Array.from(rows, (row) => row.querySelector("time")?.textContent?.trim())).toEqual(
      ["06:44", undefined, undefined, undefined, "06:45"],
    );
    await waitFor(() => expect(canvas.getAllByText("06:45")).toHaveLength(1));
  },
};

const deploy = "Deploy to staging";
const verify = "Investigate the flaky test";
const offered = {
  ...reply,
  text: "The fix is merged. All checks passed on the second run.",
  followUps: { actions: [deploy, verify].map((label) => ({ label, query: label })) },
};
const send = fn<(query: string) => Promise<undefined>>().mockResolvedValue(undefined);

export const FollowUpActions: Story = {
  args: {
    entries: [{ ...prompt, text: "Fix the failing build." }, offered],
    followUp: { seq: 2, send, edit: fn() },
  },
  async play({ canvas, userEvent, args }) {
    await userEvent.click(canvas.getByRole("button", { name: deploy }));
    await expect(args.followUp?.send).toHaveBeenCalledWith(deploy);
  },
};

export const HistoricalActions: Story = {
  args: { entries: [offered, { ...prompt, seq: 3, position: 3, text: "Deploy to staging" }] },
  async play({ canvas }) {
    await expect(
      canvas.queryByRole("group", { name: "Follow-up actions" }),
    ).not.toBeInTheDocument();
    await expect(canvas.queryByRole("button", { name: verify })).not.toBeInTheDocument();
  },
};

export const WithDetails: Story = {
  args: { entries: [prompt, { ...reply, values: [{ detailsAvailable: {} }] }] },
  async play({ canvas }) {
    await expect(canvas.getByRole("button", { name: "Details" })).toBeVisible();
  },
};
export const CodeBlock: Story = {
  args: {
    entries: [
      prompt,
      {
        ...reply,
        text: "Keep the last successful list:\n\n```ts\nconst visible = current ?? previous;\n```",
      },
    ],
  },
  async play({ canvas }) {
    const copyResponse = canvas.getByRole("button", { name: "Copy response" });
    await expect(copyResponse).toBeVisible();
    await expect(copyResponse.closest("pre")).toBeNull();
  },
};
export const Streaming: Story = {
  args: {
    entries: [
      prompt,
      {
        ...reply,
        kind: "assistant",
        running: true,
        text: "The last successful list stays visible while",
      },
    ],
  },
};

export const InlineFigure: Story = {
  args: {
    entries: [
      {
        position: 1,
        seq: 1,
        turn: 1,
        text: "Compare CI build durations across our supported targets.",
      },
      {
        position: 2,
        seq: 2,
        kind: "assistant",
        text: "Here are the latest median build durations on `main`:",
      },
      {
        position: 3,
        seq: 3,
        kind: "figure",
        text: JSON.stringify({
          version: 1,
          type: "bar",
          title: "Build Duration by Target",
          unit: "s",
          note: "Median across the last 10 runs on main.",
          items: [
            { label: "linux-x64", value: 42 },
            { label: "macos-arm64", value: 58 },
            { label: "windows-x64", value: 91 },
          ],
        }),
      },
      {
        position: 4,
        seq: 4,
        kind: "figure",
        text: JSON.stringify({
          version: 1,
          type: "table",
          title: "CI Build Matrix",
          unit: "s",
          columns: ["Target", "Build", "Test", "Cache Hit"],
          rows: [
            ["linux-x64", 42, 18, true],
            ["macos-arm64", 58, 24, true],
            ["windows-x64", 91, 37, false],
          ],
        }),
      },
      {
        position: 5,
        seq: 5,
        kind: "final",
        text: "Windows remains the slowest target because its runner has a cold cache.",
      },
    ],
  },
  async play({ canvas }) {
    await expect(canvas.getByRole("group", { name: "Build Duration by Target" })).toBeVisible();
    await expect(canvas.getByText("CI Build Matrix")).toBeVisible();
  },
};

export const RichInlineFigures: Story = {
  args: {
    entries: [
      {
        position: 1,
        seq: 1,
        turn: 1,
        text: "Show our latency trend and the release DAG with the fast-path skip edge.",
      },
      {
        position: 2,
        seq: 2,
        kind: "assistant",
        text: "Here are the latency trend and release pipeline diagram from frozen Code Mode data:",
      },
      {
        position: 3,
        seq: 3,
        kind: "figure",
        text: JSON.stringify({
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
        }),
      },
      {
        position: 4,
        seq: 4,
        kind: "figure",
        text: JSON.stringify({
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
        }),
      },
      {
        position: 5,
        seq: 5,
        kind: "final",
        text: "p95 latency dropped from 88 ms to 49 ms while the fast-path edge keeps docs-only releases direct.",
      },
    ],
  },
  async play({ canvas }) {
    await expect(
      canvas.getByRole("slider", { name: /API Latency by Release trend chart/i }),
    ).toBeVisible();
    await expect(
      canvas.getByRole("group", { name: "Release Pipeline DAG directed diagram" }),
    ).toBeVisible();
  },
};

export const TaskList: Story = {
  args: {
    entries: [
      { ...prompt, text: "List the release readiness checks." },
      {
        position: 2,
        seq: 2,
        kind: "final",
        text: [
          "### Acceptance checklist",
          "",
          "Before shipping the release, verify each gate:",
          "",
          "- [x] Streamed responses preserve formatting across reconnects",
          "- [X] Figures render cleanly in both light and dark palettes",
          "- [ ] Long-running tool calls keep output scrollable when panes resize to narrow widths",
          "  - [x] Desktop viewport",
          "  - [ ] Phone viewport",
          "- [ ] Offline threads stay visible until the machine reconnects",
        ].join("\n"),
      },
    ],
  },
  async play({ canvas }) {
    const checkboxes = canvas.getAllByRole("checkbox");
    await expect(checkboxes).toHaveLength(6);
    for (const checkbox of checkboxes) {
      await expect(checkbox).toBeDisabled();
    }
    await expect(checkboxes[0]).toBeChecked();
    await expect(checkboxes[1]).toBeChecked();
    await expect(checkboxes[2]).not.toBeChecked();
    await expect(checkboxes[3]).toBeChecked();
    await expect(checkboxes[4]).not.toBeChecked();
    await expect(checkboxes[5]).not.toBeChecked();
    await expect(canvas.queryByText(/\[ \]|\[x\]/i)).not.toBeInTheDocument();
  },
};
