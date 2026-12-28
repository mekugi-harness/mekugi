import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, within } from "storybook/test";
import Prompt from "../src/lib/Prompt.svelte";
import type { QuestionOption } from "../src/lib/protocol";
import { estimate, raiseRate } from "./mortgage";

const quote = (rate: number, annual: string): QuestionOption => ({
  label: rate + "% offer",
  preview: {
    kind: "figure",
    figure: JSON.stringify({
      type: "ui",
      version: 1,
      nodes: [{ kind: "Metric", props: { label: "Annual interest", value: annual } }],
    }),
  },
});

const meta = {
  title: "Visualizations/Async question",
  component: Prompt,
  parameters: { layout: "padded" },
} satisfies Meta<typeof Prompt>;
export default meta;
type Story = StoryObj<typeof meta>;

export const InteractiveBody: Story = {
  args: {
    item: {
      id: "mortgage-offers",
      threadId: "calculator",
      blocking: false,
      questions: [
        {
          id: "offer",
          header: "Loan offer",
          question: "Which offer should I use for the full estimate?",
          text: estimate + "\n\nWhich offer should I use for the full estimate?",
          options: [{ ...quote(4, "$4,800"), recommended: true }, quote(6, "$7,200")],
        },
      ],
    },
    onanswer: fn(async () => undefined),
  },
  async play({ canvas, userEvent, args }) {
    const preview = within(canvas.getByRole("region", { name: "Option preview" }));
    await expect(preview.getByText("$4,800")).toBeVisible();
    await expect(preview.queryByRole("slider")).not.toBeInTheDocument();
    const slider = canvas.getByRole("slider", { name: "Interest rate" });
    raiseRate(slider);
    await expect(await canvas.findByText("$600")).toBeVisible();
    await expect(canvas.getByRole("radio", { name: /4% offer/ })).toBeChecked();
    await userEvent.click(canvas.getByRole("radio", { name: /6% offer/ }));
    await expect(preview.getByText("$7,200")).toBeVisible();
    await expect(args.onanswer).not.toHaveBeenCalled();
    await userEvent.click(canvas.getByRole("button", { name: "Submit answer" }));
    await expect(args.onanswer).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ id: "mortgage-offers" }),
      [expect.objectContaining({ question: "offer", choice: 2 })],
      expect.any(AbortSignal),
    );
  },
};

const fastChecks = {
  type: "ui",
  version: 1,
  nodes: [
    {
      kind: "Display",
      props: {
        type: "table",
        version: 1,
        title: "Fast checks",
        columns: ["Job", "Time"],
        rows: [
          [{ kind: "link", label: "Unit tests", url: "https://example.org/tests" }, "24 s"],
          ["Build", "49 s"],
        ],
      },
    },
    {
      kind: "Display",
      props: {
        type: "steps",
        version: 1,
        title: "Test locally",
        items: [{ title: "Check for races", code: "go test -race ./api" }],
      },
    },
  ],
};

export const StaticPreviews: Story = {
  args: {
    item: {
      id: "check-scope",
      threadId: "ci",
      blocking: false,
      questions: [
        {
          id: "scope",
          header: "Verification",
          question: "Which checks should I run?",
          options: [
            {
              label: "Fast checks",
              recommended: true,
              preview: { kind: "figure", figure: JSON.stringify(fastChecks) },
            },
            {
              label: "Full suite",
              preview: {
                kind: "text",
                text: "Also run the [integration tests](https://example.org/ci).",
              },
            },
          ],
        },
      ],
    },
    onanswer: fn(async () => undefined),
  },
  async play({ canvas, userEvent, args }) {
    const preview = within(canvas.getByRole("region", { name: "Option preview" }));
    await expect(preview.getByRole("cell", { name: "Unit tests" })).toBeVisible();
    await expect(preview.getByText("go test -race ./api")).toBeVisible();
    await expect(preview.queryAllByRole("button")).toHaveLength(0);
    await expect(preview.queryByRole("link")).not.toBeInTheDocument();
    preview.getByRole("region", { name: "Preview figure" }).focus();
    await userEvent.tab();
    await expect(canvas.getByRole("textbox", { name: "Note (optional)" })).toHaveFocus();
    await userEvent.click(canvas.getByRole("radio", { name: "Full suite" }));
    await expect(preview.getByText(/integration tests/)).toBeVisible();
    await expect(preview.queryByRole("link")).not.toBeInTheDocument();
    await expect(args.onanswer).not.toHaveBeenCalled();
  },
};
