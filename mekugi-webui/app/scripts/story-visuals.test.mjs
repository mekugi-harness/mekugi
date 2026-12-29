import { expect, test } from "bun:test";
import { fileURLToPath } from "node:url";
import { needsCapture, storyInputs, visualSources } from "./story-visuals.mjs";

const file = (path) => fileURLToPath(new URL("../" + path, import.meta.url));
const preview = file(".storybook/preview.ts");
const theme = file("src/theme.ts");
const panel = file("src/Panel.svelte");
const icon = file("src/Icon.svelte");
const entries = {
  open: { importPath: "./stories/Panel.stories.ts" },
  closed: { importPath: "./stories/Panel.stories.ts" },
  other: { importPath: "./stories/Icon.stories.ts" },
};
const graph = {
  [preview]: [theme],
  [theme]: [],
  [file(entries.open.importPath)]: [panel],
  [file(entries.other.importPath)]: [icon],
  [panel]: [icon, panel + "?style"],
  [panel + "?style"]: [panel],
  [icon]: [],
};
const files = new Map(Object.keys(graph).map((path) => [path, "initial"]));
const ids = Object.keys(entries);
const inputs = storyInputs(files, graph, entries, ids, {});
const image = "0".repeat(64);
const previous = {
  chromium: "one",
  snapshots: Object.fromEntries(
    ids.map((id) => [id, { inputs: inputs[id], desktop: image, phone: image }]),
  ),
};

test("only changes in a story's transitive imports require new screenshots", () => {
  function captures(path, styles = {}) {
    const changed = new Map(files).set(path, "edited");
    const next = storyInputs(changed, graph, entries, ids, styles);
    return ids.filter((id) => needsCapture(previous, "one", next, id));
  }
  expect(captures(file("src/unused.ts"))).toEqual([]);
  expect(captures(panel)).toEqual(["open", "closed"]);
  expect(captures(icon)).toEqual(ids);
  expect(captures(theme)).toEqual(ids);
  expect(captures(file("scripts/story-visuals.mjs"))).toEqual(ids);
  expect(captures(file(".storybook/fonts.conf"))).toEqual(ids);
  expect(captures(panel, { "app.css": "new" })).toEqual(ids);
});

test("a new browser, new story or incomplete pair cannot reuse the record", () => {
  expect(needsCapture(previous, "two", inputs, "open")).toBe(true);
  expect(needsCapture(previous, "one", { added: "new" }, "added")).toBe(true);
  const partial = structuredClone(previous);
  delete partial.snapshots.open.phone;
  expect(needsCapture(partial, "one", inputs, "open")).toBe(true);
});

test("incomplete build graphs fail before stale images can be reused", () => {
  const broken = { ...graph };
  delete broken[icon];
  expect(() => storyInputs(files, broken, entries, ids, {})).toThrow("Incomplete Storybook graph");
});

test.each([
  ["PromptComparison", "stories/terminal/catalog.json"],
  ["IntelligentUI", "../../testdata/intelligent-ui-cards.json"],
  ["IntelligentUI", "../../testdata/intelligent-ui-filter.json"],
])("%s stories depend on %s", async (story, input) => {
  const { files: sources } = await visualSources();
  const fixture = file(input);
  const path = file(`stories/${story}.stories.ts`);
  const imports = { [preview]: [theme], [theme]: [], [path]: [fixture], [fixture]: [] };
  const stories = { test: { importPath: path } };
  const read = () => storyInputs(sources, imports, stories, ["test"], {}).test;
  const before = read();
  sources.delete(fixture);
  expect(read()).not.toBe(before);
});
