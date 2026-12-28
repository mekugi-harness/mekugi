import type { Entry } from "../src/lib/protocol";

export type AnswerFrame = {
  label: string;
  itemId: string;
  text: string;
  streaming: boolean;
  ui?: Entry["ui"];
};

// Successive frozen outputs of one answer. No client-side source parsing.
const line = (kind: string, value: string) => ({
  kind,
  props: {},
  children: [{ kind: "Value", props: { value } }],
});
const stack = (...children: object[]) => ({ kind: "Stack", props: {}, children });
const metric = (label: string, value: unknown) => ({ kind: "Metric", props: { label, value } });
const pending = (component: string) => ({ kind: "Pending", props: { for: component } });
const heading = line("Heading", "Mortgage calculator");
const description = line("Text", "Compare interest-only payments with a $500 monthly budget.");
const principal = {
  kind: "Metric",
  props: { label: "Loan principal", value: 120000, unit: "USD" },
};
const intro = stack(heading, description, principal);
const rate = { ref: "rate" };
const slider = {
  kind: "Slider",
  props: {
    label: "Interest rate",
    min: 1,
    max: 10,
    step: 1,
    unit: "%",
    value: rate,
    onChange: "rate",
  },
};

// The state declaration follows the Stack. The calculation follows the Slider.
const op = (name: string, ...args: unknown[]) => ({ op: name, args });
const bindings = [["monthly", op("/", op("*", 120000, rate), 1200)]];
const monthly = { ref: "monthly" };
const formula = {
  kind: "Math",
  props: {
    display: true,
    tex: op("+", op("+", op("+", "M = \\frac{120\\,000 \\times ", rate), "\\%}{12} = "), monthly),
  },
};
const payment = metric("Monthly payment", op("+", "$", monthly));
const chart = {
  kind: "BarChart",
  props: {
    title: "Payment vs. budget",
    x: "label",
    y: "amount",
    unit: "USD",
    data: [
      { label: "Payment", amount: monthly },
      { label: "Budget", amount: 500 },
    ],
  },
};
const base = { version: 1, type: "ui", title: "", state: {}, bindings: [] };
const withRate = { ...base, state: { rate: 4 } };
const ready = { ...withRate, nodes: [intro, slider] };
const calculated = { ...withRate, bindings, nodes: [...ready.nodes, formula, payment] };
const complete = { ...calculated, nodes: [...calculated.nodes, chart] };
const fence = "\x60\x60\x60";
// A different JSON serialization on seal must not change block identity.
const frozen = (view: object) =>
  [fence + "mekugi-view", JSON.stringify(view, null, 2), fence].join("\n");
export const estimate = frozen(calculated);

// Synthetic keydown alone does not run a browser's native range stepping.
export function raiseRate(input: HTMLElement) {
  if (!(input instanceof HTMLInputElement)) throw Error("Expected a range input");
  input.focus();
  input.stepUp(2);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

const itemId = "mortgage";
function live(label: string, revision: number, view: object): AnswerFrame {
  return { label, itemId, text: "", streaming: true, ui: { revision, view: JSON.stringify(view) } };
}

export const mortgage = {
  heading: live("Heading in progress", 1, {
    ...base,
    nodes: [stack(line("Heading", "Mortgage calcula"))],
  }),
  parent: live("First lines inside an open section", 2, {
    ...base,
    nodes: [stack(heading, description)],
  }),
  number: live("Waiting for the complete loan amount", 3, {
    ...base,
    nodes: [stack(heading, description, pending("Metric"))],
  }),
  control: live("Preparing the interest rate slider", 4, {
    ...withRate,
    nodes: [intro, pending("Slider")],
  }),
  slider: live("Try changing the interest rate", 5, ready),
  math: live("Payment formula in progress", 6, {
    ...ready,
    bindings,
    nodes: [...ready.nodes, pending("Math")],
  }),
  payment: live("Payment at your selected rate", 7, calculated),
  chart: live("Preparing the comparison", 8, {
    ...calculated,
    nodes: [...calculated.nodes, pending("BarChart")],
  }),
  plotted: live("Comparison ready", 9, complete),
  sealed: { label: "Calculator complete", itemId, text: frozen(complete), streaming: true },
  done: { label: "Answer complete", itemId, text: frozen(complete), streaming: false },
  paused: live("Generation paused", 5, ready),
  disconnected: live("Disconnected · last received answer", 5, ready),
  reattached: live("Reconnected · latest answer", 9, complete),
  interrupted: {
    label: "Stopped before the chart",
    itemId,
    text: estimate,
    streaming: false,
  },
  fallback: {
    label: "Calculator with an incomplete chart",
    itemId,
    text: [estimate, fence + "jsx", '<BarChart data={rows x="month" />', fence].join("\n"),
    streaming: false,
  },
  retry: { ...live("New attempt", 1, ready), itemId: "retry" },
  replay: { label: "Saved answer", itemId, text: frozen(complete), streaming: false },
} satisfies Record<string, AnswerFrame>;
