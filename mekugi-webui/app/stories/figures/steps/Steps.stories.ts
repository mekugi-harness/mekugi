import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn } from "storybook/test";
import Transcript from "../../../src/lib/Transcript.svelte";
import type { Model } from "../../../src/lib/figures/steps/model";

const meta = {
  title: "Conversation/Figures/Steps",
  component: Transcript,
  args: { entries: [], onselect: fn() },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;

function transcript(question: string, title: string, items: Model["items"]) {
  return {
    entries: [
      { position: 1, seq: 1, turn: 1, text: question },
      {
        position: 2,
        seq: 2,
        kind: "figure",
        text: JSON.stringify({ type: "steps", version: 2, title, items }),
      },
    ],
  };
}

export const CommandTransformation: Story = {
  args: transcript("How do I check another working directory?", "Run Git in the source directory", [
    { title: "Original invocation", code: "git status" },
    {
      title: "Add the directory after status",
      code: "git status -C src",
      diagnostic: "unknown switch 'C'",
      tone: "error",
    },
    { title: "Pass the directory to Git first", code: "git -C src status" },
  ]),
  async play({ canvas }) {
    await expect(canvas.getAllByRole("button", { name: "Copy code" })).toHaveLength(3);
    await expect(canvas.getByText("unknown switch 'C'")).toBeVisible();
  },
};

export const IncorrectAndCorrected: Story = {
  args: transcript("Why does Docker try to run --rm?", "Option order", [
    {
      title: "After the image",
      code: "docker run alpine --rm",
      diagnostic: 'exec: "--rm": executable file not found in $PATH',
      tone: "error",
    },
    {
      title: "Before the image",
      code: "docker run --rm alpine",
      tone: "success",
      text: "Docker removes the container when it exits.",
    },
  ]),
};

export const PlainExplanation: Story = {
  args: transcript("How does a cache miss work?", "Reading a missing entry", [
    { title: "Look up the key", text: "The cache returns no value." },
    { title: "Read the source", text: "The application loads the record from the database." },
    { title: "Save a copy", text: "The next request can read the cached record until it expires." },
  ]),
};

const command = "  printf '%s\\n'\t\"<img src=x> 東京\" '" + "a".repeat(140) + "'\n\n";
export const LongCommand: Story = {
  args: transcript("Can I print this markup literally?", "Print a sample", [
    { title: "Quote the input", code: command },
  ]),
  async play({ canvasElement, canvas, userEvent }) {
    await expect(canvasElement.querySelector("code")?.textContent).toBe(command);
    await expect(canvasElement.querySelector("figure img")).toBeNull();
    const clipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    const writeText = fn(async (_text: string) => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    try {
      const button = canvas.getByRole("button", { name: "Copy code" });
      button.focus();
      await userEvent.keyboard("{Enter}");
      await expect(writeText).toHaveBeenCalledWith(command);
    } finally {
      if (clipboard) Object.defineProperty(navigator, "clipboard", clipboard);
      else Reflect.deleteProperty(navigator, "clipboard");
    }
  },
};

export const MixedDiagnostic: Story = {
  args: transcript("Is the release ready?", "Release checks", [
    { title: "Inspect changes", text: "The working tree is clean.", tone: "info" },
    {
      title: "Check the tag",
      code: "git tag --list v2.1",
      diagnostic: "No matching tag.\nCheck the version in the release notes.",
      tone: "warning",
    },
    {
      title: "Hold publication",
      text: "Wait for a signed tag.",
      diagnostic: "Missing signature",
      tone: "error",
    },
  ]),
};
