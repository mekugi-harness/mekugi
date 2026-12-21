import { composeStories } from "@storybook/svelte-vite";
import { within } from "storybook/test";
import { expect, test } from "vitest";
import { page } from "vitest/browser";
import * as approvals from "../stories/Approval.stories";
import * as display from "../stories/CoverageDisplay.stories";
import * as machines from "../stories/CoverageMachines.stories";
import * as models from "../stories/ModelControl.stories";
import * as threads from "../stories/NewThread.stories";

const { HiddenHooks } = composeStories(display);
const { Ready, ProfileDraft } = composeStories(threads);
const { Decisions } = composeStories(approvals);
const { QuickSwitcher } = composeStories(machines);
const { Fast } = composeStories(models);

for (const [viewport, width, height] of [
  ["phone", 390, 844],
  ["desktop", 1280, 800],
] as const) {
  for (const theme of ["light", "dark"]) {
    test.each([Ready, ProfileDraft, Decisions, QuickSwitcher, Fast, HiddenHooks])(
      `${theme} ${viewport} $id`,
      async (story) => {
        // Vitest sizes the iframe. Storybook applies the preview decorator and runs the play steps.
        await page.viewport(width, height);
        await story.run({ globals: { ...story.globals, theme, viewport: { value: viewport } } });
        expect([window.innerWidth, window.innerHeight]).toEqual([width, height]);
        expect(document.documentElement.dataset.theme).toBe(theme);
        expect(getComputedStyle(document.documentElement).colorScheme).toBe(theme);

        const body = within(document.body);
        if (story === HiddenHooks) {
          const menu = within(body.getByRole("dialog"));
          const picker = menu.getByRole("combobox", { name: /Tool activity/ });
          const live = menu.getByRole("switch", { name: "Live Diff" });
          const presets = menu.getByLabelText("View preset").getBoundingClientRect();
          const left = (label: string) => {
            const range = document.createRange();
            range.selectNodeContents(menu.getByText(label, { exact: true }));
            return range.getClientRects()[0].left;
          };
          const box = picker.getBoundingClientRect();
          expect(left("Tool activity")).toBeCloseTo(left("Live Diff"), 0);
          expect(box.right).toBeCloseTo(live.getBoundingClientRect().right, 0);
          expect(box.top - presets.bottom).toBeGreaterThanOrEqual(8);
          return;
        }
        if (story !== Fast) return;
        const close = body.queryByRole("button", { name: "Close model settings" });
        const model = body.getByRole("radiogroup", { name: "Model" }).getBoundingClientRect();
        const effort = body
          .getByRole("radiogroup", { name: "Reasoning effort" })
          .getBoundingClientRect();
        if (viewport === "phone") {
          expect(close).toBeVisible();
          expect(effort.top).toBeGreaterThanOrEqual(model.bottom);
        } else {
          expect(close).toBeNull();
          expect(effort.left).toBeGreaterThanOrEqual(model.right);
        }
      },
    );
  }
}
