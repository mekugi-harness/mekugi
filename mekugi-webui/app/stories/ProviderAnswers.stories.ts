import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect } from "storybook/test";
import { tick } from "svelte";
import {
  applyAcpSessionUpdate,
  createAcpProjectionState,
  projectAcpTranscript,
  snapshotItemsToProjectedItems,
  type AcpProjectionState,
} from "../src/lib/acp-projection";
import ProgressiveAnswer from "./ProgressiveAnswer.svelte";
import { mortgage as m, raiseRate, type AnswerFrame } from "./mortgage";

const meta = {
  title: "Visualizations/Provider answers",
  component: ProgressiveAnswer,
} satisfies Meta<typeof ProgressiveAnswer>;
export default meta;
type Story = StoryObj<typeof meta>;

const patch = (view: string) => ({ revision: 1, start: 0, remove: 0, insert: view });
function providerFrames(provider: "agy" | "gemini") {
  const itemId = "a-1";
  const update = {
    sessionUpdate: "agent_message_chunk",
    itemId,
    streaming: true,
    generation: 1,
    sequence: 1,
  };
  const slider = m.slider.ui!.view;
  const live = applyAcpSessionUpdate(createAcpProjectionState(), { ...update, ui: patch(slider) });
  const revised = applyAcpSessionUpdate(live, {
    ...update,
    generation: 2,
    reset: true,
    ui: patch(m.payment.ui!.view),
  });
  const snapshot = (text: string, streaming: boolean): AcpProjectionState => ({
    ...createAcpProjectionState(),
    items: snapshotItemsToProjectedItems([
      {
        kind: "assistant",
        id: itemId,
        streaming,
        text,
        generation: 2,
        sequence: 9,
        ui: streaming ? m.plotted.ui : undefined,
      },
    ]),
  });
  const restored = snapshot("", true);
  const completed = applyAcpSessionUpdate(restored, {
    ...update,
    generation: 2,
    sequence: 10,
    clear: true,
    streaming: false,
    content: { type: "text", text: m.done.text },
  });
  const frame = (state: AcpProjectionState, label: string): AnswerFrame => {
    const entry = projectAcpTranscript(state, {}, undefined, "loan", undefined, provider)
      .entries[0];
    return {
      label,
      itemId: entry.itemId!,
      text: entry.text ?? "",
      streaming: !!entry.running,
      ui: entry.ui,
    };
  };
  return {
    live: frame(live, "Try changing the interest rate"),
    revised: frame(revised, "Updated estimate"),
    restored: frame(restored, "Reconnected with a comparison"),
    completed: frame(completed, "Answer complete"),
    replay: frame(snapshot(m.done.text, false), "Saved answer"),
  };
}

const agy = providerFrames("agy"),
  gemini = providerFrames("gemini");
const show = (...frames: AnswerFrame[]) => ({ args: { frames } });
export const AgyLive: Story = show(agy.live);
export const GeminiRevised: Story = show(gemini.revised);
export const AgyReconnected: Story = show(agy.restored);
export const GeminiReplay: Story = show(gemini.replay);
export const GeminiRevisionToCompletion: Story = {
  ...show(gemini.live, gemini.revised, gemini.restored, gemini.completed),
  async play({ canvas }) {
    const initialSlider = canvas.getByRole("slider");
    raiseRate(initialSlider);
    await tick();
    await expect(initialSlider).toHaveAttribute("aria-valuetext", "6%");

    const next = canvas.getByRole("button", { name: "Next" });
    // Generation 2 replacement resets stale edits from generation 1.
    next.click();
    await tick();
    await expect(canvas.getByText(gemini.revised.label)).toBeVisible();
    const revisedSlider = canvas.getByRole("slider");
    await expect(revisedSlider).toHaveAttribute("aria-valuetext", "4%");
    await expect(canvas.getByText("$400")).toBeVisible();

    // Edits made in generation 2 persist across reconnect and completion.
    raiseRate(revisedSlider);
    await tick();
    for (const step of [gemini.restored, gemini.completed]) {
      next.click();
      await tick();
      await expect(canvas.getByText(step.label)).toBeVisible();
      await expect(revisedSlider).toHaveFocus();
      await expect(canvas.getByText("$600")).toBeVisible();
    }
  },
};
