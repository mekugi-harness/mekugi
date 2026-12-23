import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, within } from "storybook/test";
import ContextBreakdownFixture from "./ContextBreakdownFixture.svelte";

const meta = {
  title: "Coverage/Context usage",
  component: ContextBreakdownFixture,
  argTypes: {
    state: {
      control: "select",
      options: ["active", "estimated", "near-compact", "error"],
    },
  },
} satisfies Meta<typeof ContextBreakdownFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const ActiveSession: Story = {
  args: { state: "active" },
  async play({ canvasElement }) {
    const body = within(canvasElement.ownerDocument.body);
    await expect(await body.findByLabelText("Context window usage grid")).toBeVisible();
    await expect(body.getByText(/132\.5k\/512\.0k tokens/)).toBeVisible();
    await expect(body.getByText(/rust-review\/SKILL\.md/)).toBeVisible();
  },
};

export const EstimatedBeforeFirstTurn: Story = {
  args: { state: "estimated" },
  async play({ canvasElement }) {
    const body = within(canvasElement.ownerDocument.body);
    await expect(await body.findByText("Estimated")).toBeVisible();
    await expect(body.getByText(/~12\.4k\/200\.0k tokens/)).toBeVisible();
  },
};

export const NearCompaction: Story = {
  args: { state: "near-compact" },
  async play({ canvasElement }) {
    const body = within(canvasElement.ownerDocument.body);
    await expect(await body.findByText(/176\.0k\/200\.0k tokens/)).toBeVisible();
  },
};

export const ErrorState: Story = {
  args: { state: "error" },
  async play({ canvasElement }) {
    const body = within(canvasElement.ownerDocument.body);
    await expect(
      await body.findByText(/Context breakdown unavailable for unloaded thread/),
    ).toBeVisible();
  },
};
