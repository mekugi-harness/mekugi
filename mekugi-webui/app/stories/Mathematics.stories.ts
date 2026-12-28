import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, waitFor } from "storybook/test";
import AssistantMarkdown from "../src/lib/AssistantMarkdown.svelte";

const meta = {
  title: "Visualizations/Mathematics",
  component: AssistantMarkdown,
} satisfies Meta<typeof AssistantMarkdown>;
export default meta;
type Story = StoryObj<typeof meta>;

const intro = "For a circle of radius $r$, doubling the radius quadruples the area.";
export const InlineAndDisplay: Story = {
  args: { text: intro + "\n\n$$\nA = \\pi r^2\n$$\n\nAt $r=5$, the area is $25\\pi$." },
  async play({ canvasElement }) {
    await waitFor(() => expect(canvasElement.querySelectorAll("math")).toHaveLength(4));
    await expect(canvasElement.querySelector("math[display=block]")).not.toBeNull();
  },
};

export const StreamingFraction: Story = {
  args: {
    text: "The average of $x^2$ and $1$ is\n\n$$\n\\frac{x^2 + 1}{",
    streaming: true,
  },
  async play({ canvasElement }) {
    await waitFor(() => expect(canvasElement.querySelectorAll("math")).toHaveLength(2));
    await expect(canvasElement).not.toHaveTextContent("frac");
    await expect(canvasElement.querySelector("[data-display]")).toBeVisible();
  },
};

export const CompletedFraction: Story = {
  args: {
    text: "The average of $x^2$ and $1$ is\n\n$$\n\\frac{x^2 + 1}{2}\n$$",
  },
  async play({ canvasElement }) {
    await waitFor(() => expect(canvasElement.querySelector("mfrac")).not.toBeNull());
  },
};

const radius = { ref: "radius" };
const circle = {
  version: 1,
  type: "ui",
  state: { radius: 5 },
  bindings: [],
  nodes: [
    {
      kind: "Slider",
      props: { label: "Radius", min: 1, max: 20, step: 1, value: radius, onChange: "radius" },
    },
    {
      kind: "Math",
      props: {
        display: true,
        tex: {
          op: "+",
          args: ["A = \\pi r^2 = \\pi \\cdot ", { op: "*", args: [radius, radius] }],
        },
      },
    },
  ],
};

export const ReactiveRadius: Story = {
  args: {
    text: [intro, "", "\x60\x60\x60mekugi-view", JSON.stringify(circle), "\x60\x60\x60"].join("\n"),
  },
  async play({ canvas, canvasElement }) {
    const equation = () => canvasElement.querySelector("math[display=block] annotation");
    await waitFor(() => expect(equation()).toHaveTextContent("25"));
    const slider = canvas.getByRole("slider", { name: "Radius" });
    slider.focus();
    if (!(slider instanceof HTMLInputElement)) throw new TypeError("Expected radius input");
    slider.stepUp();
    slider.dispatchEvent(new Event("input", { bubbles: true }));
    await waitFor(() => expect(equation()).toHaveTextContent("36"));
    await expect(slider).toHaveFocus();
  },
};

export const UnsupportedFormula: Story = {
  args: { text: "Unsupported notation: $\\unknown{x}$. The valid term $x^2$ still renders." },
  async play({ canvasElement }) {
    await waitFor(() => expect(canvasElement).toHaveTextContent("\\unknown{x}"));
    await waitFor(() => expect(canvasElement.querySelectorAll("math")).toHaveLength(1));
  },
};

export const UntrustedCommands: Story = {
  args: {
    text: "The example $\\href{https://example.org}{x}$ is inert. Compare with $x$.",
  },
  async play({ canvasElement }) {
    await waitFor(() => expect(canvasElement.querySelectorAll("math").length).toBeGreaterThan(0));
    await expect(canvasElement.querySelector("a")).toBeNull();
  },
};

export const EmptyExpression: Story = {
  args: {
    text: [
      "\x60\x60\x60mekugi-view",
      JSON.stringify({
        ...circle,
        state: { formula: "" },
        nodes: [
          {
            kind: "Input",
            props: { label: "Formula", value: { ref: "formula" }, onChange: "formula" },
          },
          { kind: "Math", props: { tex: { ref: "formula" }, display: true } },
        ],
      }),
      "\x60\x60\x60",
    ].join("\n"),
  },
  async play({ canvas, canvasElement, userEvent }) {
    await expect(canvas.getByText("Formula unavailable")).toBeVisible();
    await userEvent.type(canvas.getByRole("textbox", { name: "Formula" }), "x^2");
    await waitFor(() => expect(canvasElement.querySelector("msup")).not.toBeNull());
  },
};
