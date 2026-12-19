import { composeStories } from "@storybook/svelte-vite";
import { within } from "storybook/test";
import { expect, test } from "vitest";
import { page } from "vitest/browser";
import * as approvals from "../stories/Approval.stories";
import * as machines from "../stories/CoverageMachines.stories";
import * as models from "../stories/ModelControl.stories";
import * as threads from "../stories/NewThread.stories";

const { Ready } = composeStories(threads);
const { Decisions } = composeStories(approvals);
const { QuickSwitcher } = composeStories(machines);
const { Fast } = composeStories(models);

for (const [viewport, width, height] of [
  ["phone", 390, 844],
  ["desktop", 1280, 800],
] as const) {
  for (const theme of ["light", "dark"]) {
    test.each([Ready, Decisions, QuickSwitcher, Fast])(
      `${theme} ${viewport} $id`,
      async (story) => {
        // Vitest sizes the iframe. Storybook applies the preview decorator and runs the play steps.
        await page.viewport(width, height);
        await story.run({ globals: { ...story.globals, theme, viewport: { value: viewport } } });
        expect([window.innerWidth, window.innerHeight]).toEqual([width, height]);
        expect(document.documentElement.dataset.theme).toBe(theme);
        expect(getComputedStyle(document.documentElement).colorScheme).toBe(theme);

        if (story !== Fast) return;
        const body = within(document.body);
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
