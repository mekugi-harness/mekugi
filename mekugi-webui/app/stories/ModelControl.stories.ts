import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, within } from "storybook/test";
import { useArgs } from "storybook/preview-api";
import ModelControl from "../src/lib/ModelControl.svelte";
import { models } from "./models";

const meta = {
  title: "Conversation/Model settings",
  component: ModelControl,
  parameters: { layout: "centered" },
  args: {
    models,
    model: "atlas",
    effort: "high",
    open: true,
  },
  render(args) {
    const [, update] = useArgs();
    return {
      Component: ModelControl,
      props: {
        ...args,
        onmodel: (model: string) => update({ model, effort: "" }),
        oneffort: (effort: string) => update({ effort }),
        onfast: args.fast !== undefined ? () => update({ fast: !args.fast }) : undefined,
      },
    };
  },
  argTypes: {
    model: { control: "select", options: models.map((model) => model.id) },
    effort: { control: "select", options: ["", "low", "medium", "high"] },
  },
} satisfies Meta<typeof ModelControl>;
export default meta;
type Story = StoryObj<typeof ModelControl>;

export const Closed: Story = { args: { open: false } };
export const Compact: Story = { args: { open: false, compact: true, fast: true } };
export const Disabled: Story = { args: { open: false, disabled: true } };
export const ModelOnly: Story = { args: { model: "scribe", effort: "" } };
export const NewThread: Story = { args: { automatic: true, model: "atlas-mini", effort: "" } };
export const Standard: Story = { args: { fast: false } };
export const Fast: Story = {
  args: { fast: true },
  async play({ canvasElement }) {
    const page = within(canvasElement.ownerDocument.body);
    await expect(await page.findByRole("radio", { name: "Fast" })).toBeChecked();
    await expect(page.getByRole("radiogroup", { name: "Reasoning effort" })).toBeVisible();
  },
};
export const PhoneSheet: Story = {
  ...Fast,
  globals: { viewport: { value: "phone" } },
};
