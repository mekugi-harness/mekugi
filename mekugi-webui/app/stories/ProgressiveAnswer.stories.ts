import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, waitFor } from "storybook/test";
import { tick } from "svelte";
import ProgressiveAnswer from "./ProgressiveAnswer.svelte";
import { mortgage as m, raiseRate, type AnswerFrame } from "./mortgage";

const meta = {
  title: "Visualizations/Progressive answers",
  component: ProgressiveAnswer,
} satisfies Meta<typeof ProgressiveAnswer>;
export default meta;
type Story = StoryObj<typeof meta>;

const show = (...frames: AnswerFrame[]) => ({ args: { frames } });

export const PartialHeading: Story = {
  ...show(m.heading),
  async play({ canvas }) {
    await expect(canvas.getByRole("heading", { name: "Mortgage calcula" })).toBeVisible();
  },
};

export const OpenParent: Story = {
  ...show(m.parent),
  async play({ canvas }) {
    await expect(canvas.getByRole("heading", { name: "Mortgage calculator" })).toBeVisible();
    await expect(canvas.getByText(/Compare interest-only payments/)).toBeVisible();
  },
};

export const PartialNumber: Story = {
  ...show(m.number),
  async play({ canvas, canvasElement }) {
    await expect(canvas.getByRole("progressbar")).toBeVisible();
    await expect(canvasElement).not.toHaveTextContent("12");
  },
};

export const PartialControl: Story = {
  ...show(m.control),
  async play({ canvas }) {
    await expect(canvas.getByRole("progressbar")).toBeVisible();
    await expect(canvas.queryByRole("slider")).not.toBeInTheDocument();
  },
};

export const SliderReady: Story = show(m.slider);
export const PartialFormula: Story = {
  ...show(m.math),
  async play({ canvas }) {
    await expect(canvas.getByRole("progressbar")).toBeVisible();
    await expect(canvas.getByRole("slider")).toBeEnabled();
  },
};
export const LateBinding: Story = show(m.payment);
export const PartialChart: Story = {
  ...show(m.chart),
  async play({ canvas }) {
    await expect(canvas.getByRole("progressbar")).toBeVisible();
    await expect(canvas.getByText("$400")).toBeVisible();
    await expect(canvas.queryByText("400 USD")).not.toBeInTheDocument();
  },
};

export const ChartReady: Story = show(m.plotted);
export const Sealed: Story = show(m.sealed);
export const Completed: Story = show(m.done);

async function edit(slider: HTMLElement) {
  await expect(slider).toHaveAttribute("aria-valuetext", "4%");
  raiseRate(slider);
  await tick();
  await expect(slider).toHaveAttribute("aria-valuetext", "6%");
}

export const StepThrough: Story = {
  ...show(
    m.heading,
    m.parent,
    m.number,
    m.control,
    m.slider,
    m.math,
    m.payment,
    m.chart,
    m.plotted,
    m.sealed,
    m.done,
  ),
  async play({ canvas, canvasElement, userEvent }) {
    const next = canvas.getByRole("button", { name: "Next" });
    for (let i = 0; i < 4; i++) await userEvent.click(next);
    const slider = canvas.getByRole("slider", { name: "Interest rate" });
    await edit(slider);

    for (const frame of [m.math, m.payment, m.chart, m.plotted, m.sealed, m.done]) {
      // Advance like a server update, without moving focus to the button.
      next.click();
      await tick();
      await expect(canvas.getByText(frame.label)).toBeVisible();
      await expect(slider).toHaveFocus();
      await expect(slider).toHaveAttribute("aria-valuetext", "6%");
      if (frame !== m.math) await expect(canvas.getByText("$600")).toBeVisible();
      if (frame === m.plotted || frame === m.sealed || frame === m.done) {
        await expect(canvas.getByText("600 USD")).toBeVisible();
        await expect(canvas.queryByText("400 USD")).not.toBeInTheDocument();
      }
    }
    await waitFor(() =>
      expect(canvasElement.querySelector("math annotation")).toHaveTextContent("= 600"),
    );
  },
};

export const Paused: Story = show(m.paused);
export const Disconnected: Story = show(m.disconnected);
export const Reattached: Story = show(m.reattached);

export const Reconnect: Story = {
  ...show(m.paused, m.disconnected, m.reattached),
  async play({ canvas }) {
    const slider = canvas.getByRole("slider");
    await edit(slider);
    const next = canvas.getByRole("button", { name: "Next" });
    next.click();
    await tick();
    await expect(slider).toHaveFocus();
    await expect(slider).toHaveAttribute("aria-valuetext", "6%");
    next.click();
    await tick();
    await expect(slider).toHaveFocus();
    await expect(canvas.getByText("600 USD")).toBeVisible();
  },
};

export const Interrupted: Story = {
  ...show(m.interrupted),
  async play({ canvas }) {
    await expect(canvas.queryByRole("progressbar")).not.toBeInTheDocument();
    await edit(canvas.getByRole("slider"));
    await expect(canvas.getByText("$600")).toBeVisible();
  },
};

export const MalformedTail: Story = {
  ...show(m.fallback),
  async play({ canvas, canvasElement }) {
    await expect(canvas.getByText("$400")).toBeVisible();
    await expect(canvasElement.querySelector("pre")).toHaveTextContent("<BarChart data={rows");
    await expect(canvas.queryByText("400 USD")).not.toBeInTheDocument();
  },
};

export const Retry: Story = show(m.retry);
export const RetryAfterEdit: Story = {
  ...show(m.plotted, m.retry),
  async play({ canvas, userEvent }) {
    await edit(canvas.getByRole("slider"));
    await userEvent.click(canvas.getByRole("button", { name: "Next" }));
    await expect(canvas.getByRole("slider")).toHaveAttribute("aria-valuetext", "4%");
    await expect(canvas.queryByText("Monthly payment")).not.toBeInTheDocument();
  },
};

export const CompletedReplay: Story = {
  ...show(m.replay),
  async play({ canvas }) {
    await expect(canvas.getByText("400 USD")).toBeVisible();
    await edit(canvas.getByRole("slider"));
    await expect(canvas.getByText("600 USD")).toBeVisible();
  },
};

const lead =
  "I finished the **interest-only estimate**. Adjust the rate while I compare lenders.\n\n";
export const AsyncMessage: Story = {
  ...show({ ...m.done, itemId: "loan-update", label: "Async message", text: lead + m.done.text }),
  async play({ canvas }) {
    await expect(canvas.getByText("interest-only estimate")).toBeVisible();
    await edit(canvas.getByRole("slider"));
    await expect(canvas.getByText("600 USD")).toBeVisible();
  },
};
