import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, userEvent, within } from "storybook/test";
import TranscriptScrubber from "../src/lib/TranscriptScrubber.svelte";
import type { ScrubberLandmark } from "../src/lib/transcript-scrubber";

const sampleLandmarks: ScrubberLandmark[] = [
  {
    id: "u1",
    seq: 1,
    turnId: "t1",
    role: "user",
    turnIndex: 1,
    at: "12:14",
    snippet: "Audit why Transcript.svelte re-pins to the bottom when a tool row collapses.",
  },
  {
    id: "a1",
    seq: 4,
    turnId: "t1",
    role: "answer",
    turnIndex: 1,
    at: "12:15",
    snippet: "Collapsing a streaming tool card shrinks scrollHeight into the 28px nearBottom band.",
  },
  {
    id: "u2",
    seq: 5,
    turnId: "t2",
    role: "user",
    turnIndex: 2,
    at: "12:18",
    snippet: "Patch that in a worktree and add a regression test in browser_test.go.",
  },
  {
    id: "a2",
    seq: 8,
    turnId: "t2",
    role: "answer",
    turnIndex: 2,
    at: "12:20",
    snippet:
      "Patched follow-bottom.ts and Transcript.svelte and verified both unit and browser tests.",
  },
  {
    id: "u3",
    seq: 9,
    turnId: "t3",
    role: "user",
    turnIndex: 3,
    at: "12:21",
    snippet: "Add a left-edge vertical scrubber sitting next to the thread list sidebar.",
  },
  {
    id: "a3",
    seq: 12,
    turnId: "t3",
    role: "answer",
    turnIndex: 3,
    at: "12:23",
    snippet:
      "Added TranscriptScrubber on the left edge with violet user ticks and neutral answer ticks.",
  },
];

const longLandmarks: ScrubberLandmark[] = Array.from({ length: 40 }, (_, i) => {
  const turnIndex = Math.floor(i / 2) + 1;
  const isUserRole = i % 2 === 0;
  const minute = String(10 + (i % 50)).padStart(2, "0");
  return {
    id: isUserRole ? `u-${turnIndex}` : `a-${turnIndex}`,
    seq: i + 1,
    turnId: `t-${turnIndex}`,
    role: isUserRole ? "user" : "answer",
    turnIndex,
    at: `12:${minute}`,
    snippet: isUserRole
      ? `Prompt for turn ${turnIndex}: verify navigation and scroll synchronization.`
      : `Completed turn ${turnIndex} answer with updated tests and Storybook stories.`,
  };
});

const meta = {
  title: "Components/TranscriptScrubber",
  component: TranscriptScrubber,
  args: {
    landmarks: sampleLandmarks,
    activeIndex: 2,
    pinned: false,
    onselect: fn(),
    onlatest: fn(),
  },
  parameters: {
    layout: "fullscreen",
  },
} satisfies Meta<typeof TranscriptScrubber>;

export default meta;
type Story = StoryObj<typeof meta>;

export const Default: Story = {
  play: async ({ canvasElement, args }) => {
    const canvas = within(canvasElement);
    const slider = canvas.getByRole("slider", { name: "Scrub messages and answers" });
    await expect(slider).toHaveAttribute("aria-valuenow", "3");
    slider.focus();
    await userEvent.keyboard("{ArrowUp}");
    await expect(args.onselect).toHaveBeenCalledWith(sampleLandmarks[1], 1, { instant: false });
    const startTick = canvasElement.querySelector<HTMLElement>('[data-tick-index="2"]');
    const latestTick = canvasElement.querySelector<HTMLElement>('[data-tick-role="latest"]');
    await expect(startTick).not.toBeNull();
    await expect(latestTick).not.toBeNull();
    const startRect = startTick!.getBoundingClientRect();
    const latestRect = latestTick!.getBoundingClientRect();
    if (startRect.width > 0 && latestRect.width > 0) {
      startTick!.dispatchEvent(
        new PointerEvent("pointerdown", {
          bubbles: true,
          button: 0,
          pointerId: 1,
          pointerType: "mouse",
          clientX: startRect.left + startRect.width / 2,
          clientY: startRect.top + startRect.height / 2,
        }),
      );
      slider.dispatchEvent(
        new PointerEvent("pointermove", {
          bubbles: true,
          button: 0,
          pointerId: 1,
          pointerType: "mouse",
          clientX: latestRect.left + latestRect.width / 2,
          clientY: latestRect.top + latestRect.height / 2,
        }),
      );
      slider.dispatchEvent(
        new PointerEvent("pointerup", {
          bubbles: true,
          button: 0,
          pointerId: 1,
          pointerType: "mouse",
          clientX: latestRect.left + latestRect.width / 2,
          clientY: latestRect.top + latestRect.height / 2,
        }),
      );
      await expect(args.onlatest).toHaveBeenCalledWith({ instant: true });
      await expect(args.onlatest).toHaveBeenCalledWith({ instant: false });
    }
    slider.blur();
  },
};

export const PreviewMessage: Story = {
  args: {
    activeIndex: 2,
    previewIndex: 2,
    pinned: false,
  },
};

export const PreviewAnswer: Story = {
  args: {
    activeIndex: 3,
    previewIndex: 3,
    pinned: false,
  },
};

export const LongThreadWindowed: Story = {
  args: {
    landmarks: longLandmarks,
    activeIndex: 19,
    previewIndex: 19,
    pinned: false,
  },
  play: async ({ canvasElement, args }) => {
    const tick = canvasElement.querySelector<HTMLElement>('[data-tick-index="22"]');
    await expect(tick).not.toBeNull();
    const rect = tick!.getBoundingClientRect();
    if (rect.width === 0) return;
    await userEvent.click(tick!);
    await expect(args.onselect).toHaveBeenCalledWith(longLandmarks[22], 22, { instant: true });
    await expect(args.onselect).toHaveBeenCalledWith(longLandmarks[22], 22, { instant: false });
  },
};
