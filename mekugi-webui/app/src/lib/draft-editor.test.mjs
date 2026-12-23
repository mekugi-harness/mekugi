import assert from "node:assert/strict";
import { test } from "bun:test";
import { isDocEmpty, looksLikeMarkdown, parseMarkdownToDoc, serializeDoc } from "./draft-editor";

test("markdown roundtrips headings, inline marks, lists, blockquotes, and fenced code blocks", () => {
  const source = [
    "## Summary",
    "",
    "Check **bold**, *italic*, ~~old~~, `inline_code`, and [docs](https://example.com).",
    "",
    "- first item",
    "- second item",
    "  - nested item",
    "",
    "1. step one",
    "2. step two",
    "",
    "> quoted line",
    "",
    "```ts",
    "const x = 1;",
    "```",
  ].join("\n");

  const doc = parseMarkdownToDoc(source);
  assert.equal(isDocEmpty(doc), false);
  assert.equal(serializeDoc(doc).text, source);
});

test("prompt tokens like /commands, $skills, @paths, and snake_case are never escaped", () => {
  const source = "/compact $my_skill @src/foo_bar.ts [literal]";
  const doc = parseMarkdownToDoc(source);
  assert.equal(serializeDoc(doc).text, source);
});

test("attachment placeholders parse into atomic nodes and preserve exact offsets", () => {
  const items = [
    { id: "img-1", path: "/tmp/a.png", placeholder: "[Image 1]" },
    { id: "file-1", path: "/tmp/b.ts", fileReference: true, placeholder: "[File b.ts]" },
  ];
  const source = "Compare [Image 1] with [File b.ts] and @src/index.ts";
  const doc = parseMarkdownToDoc(source, items);
  const serialized = serializeDoc(doc);
  assert.equal(serialized.text, source);

  const atIndex = source.indexOf("@src/index.ts");
  const pos = serialized.offsetToPos(atIndex);
  assert.equal(serialized.posToOffset(pos), atIndex);

  const endPos = serialized.offsetToPos(source.length);
  assert.equal(serialized.posToOffset(endPos), source.length);
});

test("looksLikeMarkdown distinguishes structured markdown from plain sentences", () => {
  assert.equal(looksLikeMarkdown("just a regular sentence"), false);
  assert.equal(looksLikeMarkdown("# Heading"), true);
  assert.equal(looksLikeMarkdown("- item 1\n- item 2"), true);
  assert.equal(looksLikeMarkdown("use **bold** text"), true);
  assert.equal(looksLikeMarkdown("```js\nconsole.log(1)\n```"), true);
  assert.equal(looksLikeMarkdown("[link](https://example.com)"), true);
});
