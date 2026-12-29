import assert from "node:assert/strict";
import { test } from "node:test";
import { block, userBlock } from "./markdown.ts";

const render = (source) => block(source, {}, false, true);

test("assistant formulas preserve TeX before emphasis, escape handling and file discovery", () => {
  const html = block("Area $A = \\pi r^2$.\n\n$$\n\\frac{a_1 * b_2}{x/y}\n$$");
  assert.match(html, /data-tex="A = \\pi r\^2"/);
  assert.match(html, /data-tex="\\frac\{a_1 \* b_2\}\{x\/y\}" data-display/);
  assert.doesNotMatch(html, /data-file|<em>/);
  assert.match(block("$a < b$"), /data-tex="a &lt; b"/);
  assert.doesNotMatch(block('$"><img src="x">$'), /<img/);
});

test("prices, escaped dollars, code and user messages stay literal", () => {
  for (const text of [
    "$5 or $10",
    "Budget: $5-$10.",
    "\\$x\\$",
    "\x60$x$\x60",
    "\x60\x60\x60tex\n$$ x $$\n\x60\x60\x60",
    "Try $HOME and continue.",
    "The fee is $12.50",
  ])
    assert.doesNotMatch(render(text), /data-tex/);
  assert.doesNotMatch(userBlock("Show $x$"), /data-tex/);
  assert.match(block("It costs $3 for $x$ samples."), /\$3 for .*data-tex="x"/);
});

test("unfinished TeX reserves only the streaming tail, then typesets or falls back", () => {
  const partial = "The result is $\\frac{x^2 + 1}{";
  assert.match(render(partial), /The result is .*data-tex=""/);
  assert.doesNotMatch(render(partial), /frac/);
  assert.match(render(partial + "2}$."), /data-tex="\\frac\{x\^2 \+ 1\}\{2\}"/);
  assert.match(render("Below:\n\n$$\n\\frac{x}{"), /data-tex="" data-display/);
  assert.match(render("$$\nx^2\n$"), /data-tex="" data-display/);
  assert.match(render(partial + "\n\nNext paragraph."), /Next paragraph/);
  assert.match(block(partial), /\\frac/);
  assert.doesNotMatch(block("$" + "a".repeat(4097) + "$"), /data-tex/);
});
