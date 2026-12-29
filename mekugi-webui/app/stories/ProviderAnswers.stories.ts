import type { Meta, StoryObj } from "@storybook/svelte-vite";
import {
  applyAcpSessionUpdate,
  createAcpProjectionState,
  projectAcpTranscript,
  snapshotItemsToProjectedItems,
  type AcpProjectionState,
} from "../src/lib/acp-projection";
import ProgressiveAnswer from "./ProgressiveAnswer.svelte";
import { mortgage as m, type AnswerFrame } from "./mortgage";

const meta = {
  title: "Visualizations/Provider answers",
  component: ProgressiveAnswer,
} satisfies Meta<typeof ProgressiveAnswer>;
export default meta;
type Story = StoryObj<typeof meta>;

const patch = (view: string) => ({ revision: 1, start: 0, remove: 0, insert: view });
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
const restored: AcpProjectionState = {
  ...createAcpProjectionState(),
  items: snapshotItemsToProjectedItems([
    {
      kind: "assistant",
      id: itemId,
      text: "",
      streaming: true,
      generation: 2,
      sequence: 9,
      ui: m.plotted.ui,
    },
  ]),
};
const frame = (state: AcpProjectionState, label: string): AnswerFrame => {
  const entry = projectAcpTranscript(state, {}, undefined, "loan", undefined, "agy").entries[0];
  return {
    label,
    itemId: entry.itemId!,
    text: entry.text ?? "",
    streaming: !!entry.running,
    ui: entry.ui,
  };
};
export const AgyLive: Story = { args: { frames: [frame(live, "Try changing the interest rate")] } };
export const AgyReconnected: Story = {
  args: { frames: [frame(restored, "Reconnected with a comparison")] },
};
