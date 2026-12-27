import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, waitFor } from "storybook/test";
import CoverageComposerFixture from "./CoverageComposerFixture.svelte";
import { waveformBars, type VoiceControls } from "../src/lib/dictation.svelte";

// Fixed synthetic samples keep the full composer reviewable without a microphone.
const levels = Array.from({ length: waveformBars }, (_, i) =>
  Math.pow(Math.abs(Math.sin(i * 0.164) * Math.sin(i * 0.777)), 1.4),
);
const voice: VoiceControls = {
  available: true,
  agyStarting: false,
  phase: "recording",
  text: "",
  error: "",
  levels: [],
  seconds: 0,
  prewarm: fn(),
  start: fn(),
  stop: fn(),
  cancel: fn(),
  composing: false,
  finish: fn(),
};
const partial = {
  ...voice,
  levels,
  seconds: 8,
  text: "Check the release notes for breaking changes",
};
const meta = {
  title: "Composer/Dictation",
  component: CoverageComposerFixture,
  args: { draft: "", speech: voice },
} satisfies Meta<typeof CoverageComposerFixture>;
export default meta;
type Story = StoryObj<typeof meta>;

export const Ready: Story = {
  args: { speech: { ...voice, phase: undefined } },
  async play({ canvas }) {
    await expect(await canvas.findByRole("button", { name: "Dictate" })).toBeEnabled();
  },
};
export const Connecting: Story = { args: { speech: { ...voice, phase: "connecting" } } };
export const StartingAgy: Story = {
  args: { speech: { ...voice, agyStarting: true, levels, seconds: 2 } },
  async play({ canvas }) {
    await waitFor(() => expect(canvas.getByText("Starting AGY server…")).toBeVisible());
    await expect(canvas.getByRole("button", { name: "Stop dictation" })).toBeEnabled();
  },
};
export const Listening: Story = { args: { speech: voice } };
export const Partial: Story = {
  args: { speech: partial },
  async play({ canvas }) {
    await waitFor(() => expect(canvas.getByText(partial.text)).toBeVisible());
    await expect(canvas.getByRole("timer")).toHaveTextContent("0:08");
    await expect(canvas.getByRole("button", { name: "Send dictation" })).toBeEnabled();
    await expect(canvas.queryByRole("textbox")).toBeNull();
  },
};
export const LongTranscript: Story = {
  args: {
    speech: {
      ...partial,
      seconds: 76,
      text:
        partial.text +
        " and compare them with the version in production. Include any steps we need to take before upgrading, then send me a short summary of the changes that affect our users.",
    },
  },
};
export const Editing: Story = {
  args: { speech: { ...partial, phase: "editing" } },
  async play({ canvas }) {
    await expect(await canvas.findByRole("textbox", { name: "Edit dictation" })).toHaveValue(
      partial.text,
    );
    await expect(canvas.getByRole("button", { name: "Send dictation" })).toBeDisabled();
  },
};
export const Finishing: Story = {
  args: { speech: { ...partial, phase: "finishing" } },
  async play({ canvas }) {
    await expect(await canvas.findByRole("button", { name: "Send dictation" })).toBeDisabled();
    await expect(canvas.getByRole("button", { name: "Cancel dictation" })).toBeEnabled();
  },
};
export const Failed: Story = {
  args: {
    draft: "Check the release notes",
    speech: { ...voice, phase: undefined, error: "No speech detected. Try again." },
  },
};
