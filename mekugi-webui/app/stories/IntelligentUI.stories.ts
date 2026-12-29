import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, waitFor, within } from "storybook/test";
import schedule from "../../../testdata/intelligent-ui-cards.json";
import branches from "../../../testdata/intelligent-ui-filter.json";
import panels from "../../../testdata/intelligent-ui-panels.json";
import Transcript from "../src/lib/Transcript.svelte";
import { itemToEntry } from "../src/lib/stream.svelte";

const meta = {
  title: "Visualizations/Intelligent UI",
  component: Transcript,
  args: { onselect: fn(), entries: [] },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;

const ref = (key: string) => ({ ref: key });
const op = (name: string, ...args: unknown[]) => ({ op: name, args });
const part = (value: unknown) => ({ kind: "Value", props: { value } });
const threshold = ref("threshold");
const matching = ref("matching");
const rows = [
  { Check: "Integration tests", Before: 24, After: 36, Change: 50 },
  { Check: "Production build", Before: 10, After: 13, Change: 30 },
  { Check: "Unit tests", Before: 8, After: 9, Change: 12.5 },
  { Check: "Lint", Before: 20, After: 19, Change: -5 },
];
const count = op("get", matching, "length");
const regression = {
  type: "ui",
  version: 1,
  state: { threshold: 10 },
  bindings: [
    ["checks", rows],
    [
      "matching",
      op("filter", ref("checks"), "row", op(">=", op("get", ref("row"), "Change"), threshold)),
    ],
  ],
  nodes: [
    {
      kind: "Slider",
      props: {
        label: "Regression threshold",
        min: 0,
        max: 60,
        step: 5,
        unit: "%",
        value: threshold,
        onChange: "threshold",
      },
    },
    {
      kind: "Heading",
      children: [
        part(count),
        part(op("?:", op("===", count, 1), " check", " checks")),
        part(" slowed down"),
      ],
    },
    { kind: "BarChart", props: { data: matching, x: "Check", y: "Change", unit: "%" } },
    {
      kind: "Table",
      props: {
        title: "Check times in seconds",
        data: matching,
        columns: ["Check", "Before", "After"],
      },
    },
  ],
};
const fence = "\x60\x60\x60";
const inline = (view: object) => [fence + "mekugi-view", JSON.stringify(view), fence].join("\n");
const prompt = {
  seq: 1,
  position: 1,
  turn: 1,
  text: "Which checks got slower? Let me adjust the threshold.",
};
const answer = {
  seq: 2,
  position: 2,
  kind: "assistant",
  itemId: "comparison",
  running: true,
  text: "**Integration tests** added the most time, up 12 seconds.\n\n" + inline(regression),
};

export const StreamingAnswer: Story = {
  args: { entries: [prompt, answer] },
  async play({ canvas }) {
    const slider = canvas.getByRole("slider", { name: "Regression threshold" });
    await expect(slider).toHaveAttribute("aria-valuetext", "10%");
    await expect(canvas.getByRole("heading", { name: "3 checks slowed down" })).toBeVisible();
    await expect(canvas.getByRole("cell", { name: "Unit tests" })).toBeVisible();
  },
};

export const EmptyResults: Story = {
  args: {
    entries: [
      { ...answer, running: false, text: inline({ ...regression, state: { threshold: 60 } }) },
    ],
  },
};

const controls = {
  version: 1,
  type: "ui",
  state: { profile: "Staging", cache: true, workers: 4, branch: "main" },
  nodes: [
    {
      kind: "Stack",
      children: [
        {
          kind: "Markdown",
          children: [part("**Release build** · Compare the two profiles before deployment.")],
        },
        {
          kind: "Tabs",
          props: {
            label: "Profile",
            options: ["Staging", "Production"],
            value: ref("profile"),
            onChange: "profile",
          },
        },
        {
          kind: "Grid",
          props: { columns: 2 },
          children: [
            { kind: "Input", props: { label: "Branch", value: ref("branch"), onChange: "branch" } },
            {
              kind: "Select",
              props: {
                label: "Workers",
                options: [2, 4, 8],
                value: ref("workers"),
                onChange: "workers",
              },
            },
          ],
        },
        {
          kind: "Toggle",
          props: { label: "Use build cache", value: ref("cache"), onChange: "cache" },
        },
      ],
    },
    { kind: "Divider" },
    {
      kind: "Row",
      children: [
        {
          kind: "Metric",
          props: {
            label: "Estimated time",
            value: op("/", op("?:", ref("cache"), 120, 240), ref("workers")),
            unit: "s",
          },
        },
        { kind: "Badge", children: [part(ref("profile"))] },
        {
          kind: "Button",
          props: { onClick: "branch", next: "main" },
          children: [part("Reset branch")],
        },
      ],
    },
    {
      kind: "Code",
      props: { title: "build.sh" },
      children: [part("just build "), part(ref("branch"))],
    },
    {
      kind: "Details",
      props: { label: "Configuration change" },
      children: [
        {
          kind: "Diff",
          props: {
            title: "config.ts",
            before: "const workers = 1;",
            after: op("+", op("+", "const workers = ", ref("workers")), ";"),
          },
        },
      ],
    },
  ],
};
const published = itemToEntry(
  {
    type: "functionCallOutput",
    namespace: "functions",
    name: "figure",
    id: "code-mode-figure:deployment:0",
    output: JSON.stringify(controls),
  },
  1,
  1,
  "deployment",
)!;
export const PublishedView: Story = {
  args: { entries: [published] },
  async play({ canvas, userEvent, canvasElement }) {
    const input = canvas.getByRole("textbox", { name: "Branch" });
    await userEvent.clear(input);
    await userEvent.type(input, "next");
    await expect(canvasElement).toHaveTextContent("just build next");
    await userEvent.click(canvas.getByRole("button", { name: "Reset branch" }));
    await expect(input).toHaveValue("main");
    await userEvent.click(canvas.getByRole("switch", { name: "Use build cache" }));
    await expect(canvas.getByText("60 s")).toBeVisible();
    await userEvent.click(canvas.getByRole("radio", { name: "Production" }));
    await expect(canvas.getByRole("radio", { name: "Production" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    await userEvent.click(canvas.getByText("Configuration change"));
    await expect(canvas.getByText("config.ts")).toBeVisible();
    await userEvent.click(canvas.getByRole("combobox", { name: /Workers/ }));
    await userEvent.click(await within(document.body).findByRole("option", { name: "8" }));
    await expect(canvas.getByText("30 s")).toBeVisible();
  },
};

const rainfall = (tab = "data", min = 0) => ({
  entries: [
    { ...prompt, text: "Which days had at least 20 mm of rain? Show me how you counted." },
    {
      ...answer,
      running: false,
      text: "Only **Tuesday** passed 20 mm.\n\n" + inline({ ...panels.view, state: { tab, min } }),
    },
  ],
});

export const DailyTotals: Story = {
  args: rainfall(),
  async play({ canvas, userEvent }) {
    const method = canvas.getByRole("radio", { name: "Method" });
    const filter = canvas.getByRole("combobox", { name: /Rainfall/ });
    await userEvent.click(filter);
    await userEvent.click(
      await within(document.body).findByRole("option", { name: "20 mm or more" }),
    );
    await waitFor(() => expect(within(document.body).queryByRole("listbox")).toBeNull());
    await expect(canvas.getByRole("button", { name: "Show all days" })).toBeVisible();
    await userEvent.click(method);
    await expect(method).toHaveFocus();
    await expect(canvas.queryByRole("combobox")).toBeNull();
    await expect(canvas.getByRole("heading", { name: "Measuring rainfall" })).toBeVisible();
    await userEvent.click(canvas.getByRole("button", { name: "Back to daily totals" }));
    await expect(canvas.getByRole("radio", { name: "Daily totals" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    await userEvent.click(canvas.getByRole("button", { name: "Show all days" }));
    await expect(canvas.queryByRole("button", { name: "Show all days" })).toBeNull();
    await expect(canvas.getByText("All days")).toBeVisible();
  },
};

export const HeavyRain: Story = { args: rainfall("data", 20) };
export const RainfallMethod: Story = { args: rainfall("notes") };

function releaseSchedule(build: number) {
  return {
    entries: [
      { ...prompt, text: "Which runner can get a release ready in eight minutes?" },
      {
        ...answer,
        running: false,
        text:
          "The **parallel runner** finishes in seven minutes, four faster than standard.\n\n" +
          inline({ ...schedule.view, state: { build } }),
      },
    ],
  };
}

export const BuildProfiles: Story = {
  args: releaseSchedule(9),
  async play({ canvas, userEvent }) {
    await expect(canvas.getByText(/Ready · 11 min/, { selector: "span" })).toBeVisible();
    await userEvent.click(canvas.getByRole("button", { name: "Use Parallel" }));
    await expect(canvas.getByRole("button", { name: "Using Parallel" })).toHaveFocus();
    await expect(canvas.getByText(/Ready · 7 min/, { selector: "span" })).toBeVisible();
    await expect(canvas.getByText("passed")).toBeVisible();
  },
};

export const ParallelBuild: Story = { args: releaseSchedule(5) };

const branchFilter = (name = "") => ({
  entries: [
    { ...prompt, text: "Which branch should I build?" },
    { ...answer, running: false, text: inline({ ...branches.view, state: { all: true, name } }) },
  ],
});

export const FilterBranches: Story = {
  args: branchFilter(),
  async play({ canvas, userEvent }) {
    const input = canvas.getByRole("textbox", { name: "Branch" });
    await userEvent.click(canvas.getByText("main", { selector: "summary" }));
    await userEvent.click(canvas.getByRole("switch", { name: "Show failed builds" }));
    await expect(canvas.getByRole("button", { name: "Use main" })).toBeVisible();
    await userEvent.type(input, "test");
    await expect(input).toHaveFocus();
    await expect(input).toHaveValue("test");
    await expect(canvas.getByText("No matching rows")).toBeVisible();
    await userEvent.clear(input);
    await expect(canvas.getByText("passed")).toBeVisible();
  },
};

export const NoMatchingBuilds: Story = { args: branchFilter("test") };

export const EmbeddedEvidence: Story = {
  args: {
    entries: [
      {
        ...answer,
        running: false,
        text: inline({
          version: 1,
          type: "ui",
          nodes: [
            {
              kind: "LineChart",
              props: {
                x: "release",
                y: "P95",
                unit: "ms",
                title: "Response time",
                data: [
                  { release: "v1", P95: 80 },
                  { release: "v2", P95: 62 },
                  { release: "v3", P95: 47 },
                ],
              },
            },
            {
              kind: "Display",
              props: {
                type: "diagram",
                title: "Checkout",
                nodes: [
                  { id: "a", label: "Cart" },
                  { id: "b", label: "Payments" },
                ],
                edges: [{ from: "a", to: "b" }],
              },
            },
          ],
        }),
      },
    ],
  },
};

export const UnsupportedView: Story = {
  args: {
    entries: [
      {
        ...answer,
        running: false,
        text:
          "The first result is unavailable.\n\n" +
          inline({ version: 2, type: "ui" }) +
          "\n\nThe build passed.",
      },
    ],
  },
  async play({ canvas }) {
    await expect(canvas.getByText("Unsupported or invalid interactive view")).toBeVisible();
    await expect(canvas.getByText("The build passed.")).toBeVisible();
  },
};

export const QuotedByUser: Story = {
  args: {
    entries: [
      {
        ...prompt,
        text:
          "What does this example do?\n\n" +
          inline({
            version: 1,
            type: "ui",
            nodes: [{ kind: "Heading", children: [part("Do not promote")] }],
          }),
      },
    ],
  },
  async play({ canvas }) {
    await expect(canvas.queryByRole("heading", { name: "Do not promote" })).not.toBeInTheDocument();
  },
};
