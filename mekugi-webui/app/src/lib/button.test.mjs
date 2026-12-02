import { renderModules } from "../../test/render.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";

const { load, render } = await renderModules();

const { default: Fixture } = await load("/test/ButtonFixture.svelte");

// A tooltip wraps the button without changing what it submits or is called.
test("tooltip buttons keep their form type, identity and accessible name", () => {
  const html = render(Fixture).body;
  const tag = (id) => html.match(new RegExp(`<button[^>]*\\bid="${id}"[^>]*>`))?.[0] ?? "";
  for (const [id, type, label] of [
    ["submit-check", "submit", "Send check"],
    ["reset-check", "reset", "Reset check"],
    ["plain-check", "button", "Close check"],
  ]) {
    const element = tag(id);
    assert.ok(element, `${id} renders one button carrying its id`);
    assert.match(element, new RegExp(`\\btype="${type}"`));
    assert.match(element, new RegExp(`\\baria-label="${label}"`));
    assert.doesNotMatch(element, /\btitle=/);
  }
});
