import assert from "node:assert/strict";
import { afterAll, test } from "bun:test";

let saved = null;
let blocked = false;
afterAll(() => {
  delete globalThis.document;
});
globalThis.document = { documentElement: { dataset: {} } };
globalThis.localStorage = {
  getItem: () => saved,
  setItem: (_key, value) => {
    if (blocked) throw new Error("Storage unavailable");
    saved = value;
  },
};

const { preferences } = await import("./preferences.svelte.ts");
const Preferences = preferences.constructor;

test("defaults start in Focus preset with hooks on errors-only and sumi palette", () => {
  saved = null;
  const owner = new Preferences();
  owner.apply();
  assert.equal(owner.hooks, "errors");
  assert.equal(owner.tools, "auto");
  assert.equal(owner.eventLabels, false);
  assert.equal(owner.thoughts, "collapsed");
  assert.equal(owner.timestamps, "auto");
  assert.equal(owner.telemetry, "compact");
  assert.equal(owner.diffWrap, true);
  assert.equal(owner.palette, "sumi");
  assert.equal(owner.preset, "focus");
  assert.equal(document.documentElement.dataset.palette, "sumi");
});

test("invalid or corrupt saved payloads fall back cleanly to defaults", () => {
  saved = "{bad json";
  let owner = new Preferences();
  assert.equal(owner.hooks, "errors");
  assert.equal(owner.palette, "sumi");

  saved = JSON.stringify({ hooks: "bogus", tools: "bogus", palette: "neon", timestamps: "bogus" });
  owner = new Preferences();
  assert.equal(owner.hooks, "errors");
  assert.equal(owner.palette, "sumi");
  assert.equal(owner.timestamps, "auto");
  assert.equal(owner.tools, "auto");
  assert.equal(owner.preset, "focus");
});

test("saved timestamp choices override the Focus default", () => {
  for (const timestamps of ["hover", "off"]) {
    saved = JSON.stringify({ timestamps });
    const owner = new Preferences();
    assert.equal(owner.timestamps, timestamps);
    assert.equal(owner.preset, "custom");
    owner.applyPreset("focus");
    assert.equal(owner.timestamps, "auto");
  }
});

test("presets, toggles, and palette updates persist and restore", () => {
  saved = null;
  const owner = new Preferences();
  owner.applyPreset("debug");
  assert.equal(owner.preset, "debug");
  assert.equal(owner.hooks, "all");
  assert.equal(owner.timestamps, "auto");
  assert.equal(owner.telemetry, "detailed");

  owner.setEventLabels(true);
  owner.setPalette("violet");
  assert.equal(document.documentElement.dataset.palette, "violet");

  const restored = new Preferences();
  assert.equal(restored.preset, "debug");
  assert.equal(restored.tools, "expanded");
  assert.equal(restored.eventLabels, true);
  assert.equal(restored.palette, "violet");

  restored.toggleDebug();
  assert.equal(restored.preset, "focus");
  assert.equal(restored.hooks, "errors");

  assert.equal(restored.tools, "auto");
  restored.setTools("compact");
  assert.equal(new Preferences().tools, "compact");
  restored.toggleHooks();
  assert.equal(restored.hooks, "all");
  restored.toggleHooks();
  assert.equal(restored.hooks, "errors");
});

test("storage failure still applies changes in memory and clears once writable", () => {
  blocked = true;
  preferences.setPalette("mono");
  assert.equal(document.documentElement.dataset.palette, "mono");
  assert.match(preferences.storageError, /could not be saved/);

  blocked = false;
  preferences.setPalette("sumi");
  assert.equal(document.documentElement.dataset.palette, "sumi");
  assert.equal(preferences.storageError, undefined);
});

test("diff line wrapping defaults on and persists across reloads", () => {
  saved = null;
  const owner = new Preferences();
  assert.equal(owner.diffWrap, true);

  owner.toggleDiffWrap();
  assert.equal(owner.diffWrap, false);
  assert.equal(JSON.parse(saved).diffWrap, false);

  const reloaded = new Preferences();
  assert.equal(reloaded.diffWrap, false);
  assert.equal(reloaded.preset, "focus");

  reloaded.setDiffWrap(true);
  assert.equal(reloaded.diffWrap, true);
  assert.equal(JSON.parse(saved).diffWrap, true);
});
