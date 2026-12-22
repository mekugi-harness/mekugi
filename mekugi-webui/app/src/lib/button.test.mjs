import { renderModules } from "../../test/render.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { buttonVariants } from "./ui/button/variants.ts";
import { cn } from "./utils.ts";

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

test("ghost icon buttons stay flat at rest while elevated buttons carry a raised surface", () => {
  for (const props of [
    { variant: "ghost", size: "sm", shape: "icon" },
    { variant: "ghost", size: "lg", shape: "round" },
    { variant: "ghost", size: "icon-sm", shape: "text" },
  ]) {
    const classes = cn(buttonVariants(props)).split(/\s+/);
    assert.ok(!classes.includes("bg-popover"), "ghost icon button stays transparent at rest");
    assert.ok(!classes.includes("bg-ui-muted"), "ghost icon button has no muted fill at rest");
    assert.ok(!classes.includes("shadow-xs"), "ghost icon button has no elevation shadow");
  }

  for (const props of [
    { variant: "elevated", size: "sm", shape: "icon" },
    { variant: "elevated", size: "sm", shape: "round" },
    { variant: "elevated", size: "md", shape: "icon" },
  ]) {
    const classes = cn(buttonVariants(props)).split(/\s+/);
    assert.ok(classes.includes("border-0"), "elevated button is borderless");
    assert.ok(classes.includes("bg-popover"), "elevated button has raised surface");
    assert.ok(classes.includes("shadow-xs"), "elevated button has elevation shadow");
    assert.ok(classes.includes("hover:bg-ui-accent"), "elevated button steps up on hover");
    assert.ok(classes.includes("max-sm:h-8"), "elevated icon button stays compact on phone");
    assert.ok(classes.includes("max-sm:w-8"), "elevated icon button stays compact on phone");
    assert.ok(
      classes.includes("max-sm:after:size-11"),
      "elevated icon button preserves 44px phone hit area",
    );
    if (props.shape === "round") {
      assert.ok(classes.includes("rounded-full"), "round elevated button is circular");
    }
  }

  const lgRound = cn(buttonVariants({ variant: "destructive", size: "lg", shape: "round" })).split(
    /\s+/,
  );
  assert.ok(
    lgRound.includes("[&_svg:not([class*='size-'])]:size-5"),
    "large round icon buttons scale icons to size-5",
  );
});
