import { renderModules } from "../../test/render.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";

const { load, render } = await renderModules();

// The agent view follows the page address from the moment it loads.
globalThis.location ??= new URL("http://localhost/");
globalThis.addEventListener ??= () => {};
const { default: Transcript } = await load("$lib/Transcript.svelte");
const { preferences } = await load("$lib/preferences.svelte.ts");
const thought = (seq, label, live = false) => ({
  seq,
  position: seq,
  agent: "/root",
  kind: "reasoning",
  running: live,
  values: label ? [{ kind: "reasoning", label, body: `**${label}**\n\n${label} body`, live }] : [],
});

test("consecutive visible reasoning shares a latest-headed row across hidden entries", () => {
  const previous = preferences.thoughts;
  const hooks = preferences.hooks;
  try {
    preferences.setThoughts("collapsed");
    preferences.setHooks("off");
    const entries = [
      thought(1, "First"),
      thought(2),
      { seq: 3, position: 3, kind: "hook", values: [] },
      thought(4, "Latest", true),
      { seq: 5, position: 5, kind: "user", text: "Steer" },
      thought(6, "After"),
    ];
    const html = render(Transcript, { props: { entries } }).body;
    assert.equal((html.match(/data-entry="/g) ?? []).length, 3);
    assert.match(html, /2 thoughts/);
    assert.match(html, /Latest body/);
    assert.match(html, /aria-expanded="false"/);
    assert.match(html, /First body/);
    assert.match(html, /After/);
    preferences.setThoughts("expanded");
    const expanded = render(Transcript, { props: { entries } }).body;
    assert.match(expanded, /aria-expanded="true"/);
    assert.match(expanded, /First body/);
    assert.match(expanded, /Latest body/);
  } finally {
    preferences.setThoughts(previous);
    preferences.setHooks(hooks);
  }
});
