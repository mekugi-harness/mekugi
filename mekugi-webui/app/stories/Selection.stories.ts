import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, waitFor, within } from "storybook/test";
import SelectionFixture from "./SelectionFixture.svelte";

const meta = {
  title: "Conversation/Selection",
  component: SelectionFixture,
  parameters: { layout: "fullscreen" },
  args: { onstart: fn() },
} satisfies Meta<typeof SelectionFixture>;
export default meta;

export const RunCitation: StoryObj<typeof meta> = {
  args: {
    run: {
      type: "commandExecution",
      id: "exec-00000000-0000-4000-8000-000000000042",
      command: "bun run check",
      cwd: "/repo",
      processId: null,
      pluginId: null,
      scriptPath: null,
      source: "agent",
      status: "failed",
      commandActions: [],
      aggregatedOutput:
        "Checking release\nsrc/index.ts:42:5\nExpected <number>, got <string>.\n1 error found.\n",
      exitCode: 1,
      durationMs: 380,
    },
  },
  async play({ canvas }) {
    const block = await canvas.findByRole("link", { name: "Open command output: type check" });
    await expect(block.querySelector("pre > code")?.textContent).toBe(
      "src/index.ts:42:5\nExpected <number>, got <string>.",
    );
    await expect(canvas.getByRole("button", { name: "Copy code" })).toBeVisible();
    await expect(block.closest(".prose")).not.toHaveTextContent("Checking release");
  },
};

export const OpenRunCitation: StoryObj<typeof meta> = {
  args: RunCitation.args,
  async play({ canvas, userEvent }) {
    await userEvent.click(
      await canvas.findByRole("link", { name: "Open command output: type check" }),
    );
    const mark = await canvas.findByLabelText("Lines 2–3");
    await expect(mark).toHaveTextContent("Expected <number>, got <string>.");
    await expect(mark.closest("pre")).toHaveTextContent(/Checking release.*1 error found/);
    await expect(canvas.getByRole("heading", { name: "Command output" })).toBeVisible();
  },
};

export const PendingQuestion: StoryObj<typeof meta> = {
  async play({ canvas, canvasElement, userEvent, args }) {
    const phrase = "parallel runner";
    const note = await canvas.findByRole("textbox", { name: /Note/ });
    const composer = () => canvasElement.querySelector<HTMLElement>("#composer-text")!;
    const select = () =>
      document.getSelection()?.selectAllChildren(canvas.getByText(phrase, { selector: "strong" }));
    const click = async (name: string) =>
      userEvent.click(await canvas.findByRole("button", { name }));

    await click("Reference");
    await expect(note).toHaveValue(phrase);
    await expect(note).toHaveFocus();

    await expect(composer()).toHaveTextContent(/^Keep this draft$/);
    select();
    await click("Ask in /btw");
    await expect(await canvas.findByRole("region", { name: "Side answer" })).toBeVisible();
    await expect(args.onstart).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        threadId: "side",
        input: [expect.objectContaining({ type: "text", text: phrase })],
      }),
    );
    await expect(composer()).toHaveTextContent(/^Keep this draft$/);
    await expect(note).toHaveValue(phrase);

    await userEvent.click(canvas.getByRole("radio", { name: "Other" }));
    const answer = canvas.getByRole("textbox", { name: /Your answer/ }) as HTMLTextAreaElement;
    await userEvent.type(answer, "Use it.");
    answer.setSelectionRange(4, 6);
    await userEvent.click(canvas.getByRole("link", { name: "Build plan" }));
    const page = within(document.body);
    const line = await page.findByLabelText("Lines 1–1");
    document.getSelection()?.selectAllChildren(line);
    const ask = await page.findByRole("button", { name: "Ask in /btw" });
    await waitFor(() => {
      const button = ask.getBoundingClientRect();
      const selection = line.getBoundingClientRect();
      expect(
        Math.min(Math.abs(button.top - selection.bottom), Math.abs(selection.top - button.bottom)),
      ).toBeLessThan(16);
    });
    await userEvent.click(await page.findByRole("button", { name: "Reference" }));
    await expect(answer).toHaveFocus();
    await expect(answer).toHaveValue("Use fast runner.");

    const close = page.queryByRole("button", { name: "Close details" });
    if (close) await userEvent.click(close);
    await userEvent.click(composer());
    await expect(composer()).toHaveFocus();
    composer().blur();
    select();
    await click("Reference");
    await expect(answer).toHaveValue("Use fast runner.");
    await expect(composer()).toHaveTextContent("[Selected message]");
    await click("Submit answer");
    await expect(args.onstart).toHaveBeenLastCalledWith(
      expect.objectContaining({
        threadId: "main",
        input: [
          expect.objectContaining({
            text: expect.stringContaining('"other":"Use fast runner."'),
          }),
        ],
      }),
    );
  },
};
