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
