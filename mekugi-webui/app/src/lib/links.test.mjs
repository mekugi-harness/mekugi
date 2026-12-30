import assert from "node:assert/strict";
import { test } from "node:test";
import { detailRange, parseDetailLink } from "./detail-link.ts";
import { highlight } from "./highlight.ts";
import {
  block,
  hasBlockMarkdown,
  inline,
  isMarkdownPreview,
  referenceContext,
  toolLabel,
  userBlock,
} from "./markdown.ts";

test("automatic and Markdown web links navigate safely", () => {
  const html = block(
    "https://example.com/auto [Website](https://example.com/markdown) user@example.com",
  );
  assert.match(
    html,
    /href="https:\/\/example.com\/auto" target="_blank" rel="noopener noreferrer"/,
  );
  assert.match(html, /href="https:\/\/example.com\/markdown"[^>]*>Website<\/a>/);
  assert.match(html, /href="mailto:user@example.com"/);
});

test("machine-local Markdown links retain the shared file target", () => {
  const html = block(
    "[Source](</workspace/a b.go#L12-L14>) [Relative](src/a%20b.go#L12) " +
      "[File](file:///workspace/source.go#L12) [Legacy](/workspace/source.go:12)",
  );
  assert.match(html, /<a href="#activity-details" data-file-link="\/workspace\/a b.go#L12-L14"/);
  assert.match(html, /data-file-link="src\/a b.go#L12"/);
  assert.match(html, /data-file-link="file:\/\/\/workspace\/source.go#L12"/);
  assert.match(html, /data-file-link="\/workspace\/source.go:12"/);
  assert.doesNotMatch(html, /href="#"/);
  assert.doesNotThrow(() => block("[Literal](a%ZZ.md)"));
});

test("run Markdown links retain the native detail target without navigating to the scheme", () => {
  const run = "mekugi:run/exec-00000000-0000-4000-8000-000000000042";
  const html = block(
    `[Run](${run}) [Line](${run}#L3) [Range](${run}#L3-L5) [Legacy](${run}:3-5) [Other](mekugi:other/call_42)`,
  );
  for (const suffix of ["", "#L3", "#L3-L5", ":3-5"])
    assert.ok(html.includes(`data-run-link="${run}${suffix}"`));
  assert.match(html, /href="#activity-details"/);
  assert.doesNotMatch(html, /href="mekugi:|data-file-link|data-run-link="mekugi:other/);
});

test("detail targets preserve original file and execution line ranges", () => {
  const path = "file:///workspace/a%20b.go#L12-L14";
  assert.deepEqual(parseDetailLink(path), {
    kind: "file",
    path: "/workspace/a b.go",
    label: path,
    range: { first: 12, last: 14 },
  });
  assert.equal(parseDetailLink("file://elsewhere/workspace/a.go#L12"), undefined);
  assert.equal(parseDetailLink("file:///workspace/a.go#L14-L12"), undefined);
  const itemId = "exec-00000000-0000-4000-8000-000000000042";
  assert.deepEqual(parseDetailLink(`mekugi:run/${itemId}:3-5`), {
    kind: "run",
    itemId,
    range: { first: 3, last: 5 },
  });
  assert.equal(parseDetailLink(`mekugi:run/${itemId}#L0`), undefined);
  assert.deepEqual(detailRange("first\r\nsecond\r\nthird\nfourth", { first: 2, last: 3 }), {
    before: "first\r\n",
    marked: "second\r\nthird",
    after: "\nfourth",
  });
  assert.equal(detailRange("a\nb\n", { first: 1, last: 3 }), undefined);
  const clipped = "first\ncut-off\n... 300 bytes omitted ...\nlast";
  assert.equal(detailRange(clipped, { first: 2, last: 2 }, true), undefined);
  assert.equal(detailRange(clipped, { first: 1, last: 1 }, true)?.marked, "first");
});

test("untrusted links and images never execute or fetch automatically", () => {
  const html = block(
    "<script>alert(1)</script> [unsafe](javascript:alert(1)) ![Remote](https://example.com/image.png) [fragment](#heading)",
  );
  assert.doesNotMatch(html, /<script>|<img|href="javascript:|data-file-link="#heading"/);
  assert.match(html, /&lt;script&gt;/);
  assert.match(html, /data-markdown-image="https:\/\/example.com\/image.png" data-alt="Remote"/);
  assert.doesNotMatch(html, /src="https:/);
});

test("reply sections retain original-document reference links", () => {
  const summary = "Done.\n\n[evidence]: https://example.com/evidence";
  const details = "See [evidence] for the result.";
  const context = referenceContext(`## Summary\n${summary}\n## Details\n${details}`);
  const html = block(details, context);
  assert.match(html, /href="https:\/\/example.com\/evidence"[^>]*>evidence<\/a>/);
  assert.doesNotMatch(html, /Done|<h2>/);
  assert.doesNotMatch(block(details), /<a /);
});

test("question and preview Markdown renders inline code, fences, and line breaks safely", () => {
  assert.equal(
    inline("Render `Prompt.svelte` with **Markdown**"),
    'Render <span class="file-candidate" data-file-candidate="Prompt.svelte"><code>Prompt.svelte</code></span> with <strong>Markdown</strong>',
  );
  assert.equal(
    inline("Run `bun pm cache rm` with **care**"),
    "Run <code>bun pm cache rm</code> with <strong>care</strong>",
  );
  const preview = block(
    "Line 1 with `inline`\nLine 2\n\n```ts\nconst x = 1;\n```\n\n<b>literal</b>",
    undefined,
    true,
  );
  assert.match(preview, /Line 1 with <code>inline<\/code><br>\nLine 2/);
  assert.match(preview, /<pre><code class="language-ts">const x = 1;\n<\/code><\/pre>/);
  assert.match(preview, /&lt;b&gt;literal&lt;\/b&gt;/);
  assert.doesNotMatch(preview, /<b>literal<\/b>/);

  assert.equal(isMarkdownPreview("Name       Size\nreport.md  12 KB"), false);
  assert.equal(isMarkdownPreview("Name       Size   \nreport.md  12 KB  "), false);
  assert.equal(isMarkdownPreview("<b>Plain text, not HTML.</b>"), false);
  assert.equal(isMarkdownPreview("Line 1\\\nLine 2"), true);
  assert.equal(isMarkdownPreview("```ts\nconst x = 1;\n```"), true);
  assert.equal(isMarkdownPreview("Use `Prompt.svelte`"), true);
  assert.equal(isMarkdownPreview("**Keep unchanged fixtures.**"), true);
  assert.equal(isMarkdownPreview("Release plan\n\n1. Canary\n2. Expand"), true);

  assert.equal(hasBlockMarkdown("Render `Prompt.svelte` with **Markdown**?"), false);
  assert.equal(hasBlockMarkdown("[ref]: https://example.com"), false);
  assert.equal(hasBlockMarkdown("Option A\nLine 2"), true);
  assert.equal(hasBlockMarkdown("See [docs]\n\n[docs]: https://example.com"), true);
  assert.equal(hasBlockMarkdown("Check this:\n```go\nfunc ok() {}\n```"), true);
  assert.equal(hasBlockMarkdown("First paragraph\n\nSecond paragraph"), true);
  assert.match(
    inline("See [docs]", referenceContext("[docs]: https://example.com")),
    /href="https:\/\/example\.com"/,
  );
});

test("file-shaped code spans and bare paths become workspace-checked candidates", () => {
  const html = block(
    "Edited `scripts/disk-clean.ts:12` and `README.md`, then src/lib/markdown.ts, " +
      "(see /workspace/notes.txt). [Alt](docs/guide.md)",
  );
  assert.match(
    html,
    /<span class="file-candidate" data-file-candidate="scripts\/disk-clean.ts:12"><code>scripts\/disk-clean.ts:12<\/code><\/span>/,
  );
  assert.match(html, /data-file-candidate="README.md"><code>README.md<\/code><\/span>,/);
  assert.match(html, /data-file-candidate="src\/lib\/markdown.ts">src\/lib\/markdown.ts<\/span>, /);
  assert.match(html, /\(see <span [^>]*data-file-candidate="\/workspace\/notes.txt">/);
  // Explicit Markdown links stay links without a workspace check.
  assert.match(html, /<a href="#activity-details" data-file-link="docs\/guide.md"[^>]*>Alt<\/a>/);
  assert.doesNotMatch(html, /data-file-link="(?!docs)/);
});

test("only local Markdown image links request a preview", () => {
  const html = block(
    "[Layout](file:///repo/a%20b.png) [Photo](photo.JPG) [Web](https://example.com/a.png) " +
      "[Remote](file://other/repo/a.png) [Range](photo.png#L2) [Movie](example.mp4)",
  );
  assert.deepEqual(
    [...html.matchAll(/data-image-preview="([^"]+)"/g)].map((match) => match[1]),
    ["file:///repo/a%20b.png", "photo.JPG"],
  );
});

test("local file URLs in text and code use the same workspace checks as paths", () => {
  const html = block(
    "See file:///repo/a%20b.go#L2-L3, `file:///repo/Makefile` and " +
      "file://remote/repo/a.go file:///repo/b%ZZ.go file:///repo/c.go#L0",
  );
  assert.deepEqual(
    [...html.matchAll(/data-file-candidate="([^"]+)"/g)].map((match) => match[1]),
    ["file:///repo/a%20b.go#L2-L3", "file:///repo/Makefile"],
  );
});

test("other code, prose, and tool labels are not file candidates", () => {
  const html = block(
    "Run `bun pm cache rm` with `--dry-run` on `std::io` at `/1/x`; 700G / 938G, `git worktree remove`.",
  );
  assert.doesNotMatch(html, /data-file|<a /);
  assert.doesNotMatch(toolLabel("Read `src/a.go`", "Read"), /data-file/);
});

test("highlight preserves newlines as text rather than <br> so multiline code never collapses", async () => {
  const source = '// line 1\n// line 2\n{\n\t"a": 1\n}';
  const html = await highlight(source, "jsonc");
  assert.ok(html, "expected jsonc highlight HTML");
  assert.equal(html.includes("<br"), false);
  const plain = html
    .replace(/<[^>]+>/g, "")
    .replaceAll("&quot;", '"')
    .replaceAll("&lt;", "<")
    .replaceAll("&gt;", ">")
    .replaceAll("&amp;", "&");
  assert.equal(plain, source);
});

test("GFM task lists render read-only checkboxes without literal brackets", () => {
  const html = block(
    [
      "- [ ] Open item",
      "- [x] Completed item with `README.md` and **bold**",
      "- [X] Uppercase checked",
      "  - [ ] Nested task",
      "  - [x] Nested done",
    ].join("\n"),
  );
  assert.match(html, /<ul class="contains-task-list">/);
  assert.equal((html.match(/class="task-list-item"/g) ?? []).length, 5);
  assert.equal(
    (html.match(/<input class="task-list-item-checkbox" type="checkbox" disabled>/g) ?? []).length,
    2,
  );
  assert.equal(
    (html.match(/<input class="task-list-item-checkbox" type="checkbox" checked disabled>/g) ?? [])
      .length,
    3,
  );
  assert.match(html, /data-file-candidate="README.md"><code>README.md<\/code><\/span>/);
  assert.doesNotMatch(html, /\[[ xX]\]/);

  // Loose lists, ordered lists, localOnly, and user messages also support task lists.
  const loose = block("- [ ] First\n\n- [x] Second");
  assert.match(
    loose,
    /<li class="task-list-item">\n<p><input class="task-list-item-checkbox" type="checkbox" disabled>First<\/p>\n<\/li>/,
  );
  assert.match(block("1. [x] Step one"), /<ol class="contains-task-list">/);
  assert.match(block("- [ ] View item", { localOnly: true }), /task-list-item-checkbox/);
  assert.match(userBlock("- [x] User checklist"), /task-list-item-checkbox/);

  // Non-GFM markers stay literal text.
  const literal = block(
    "- [ ]no-space\n- [y] invalid\n- [ ]*no-space*\n\n```md\n- [ ] fenced\n```",
  );
  assert.doesNotMatch(literal, /task-list-item-checkbox/);
  assert.match(literal, /\[ \]no-space/);
  assert.match(literal, /\[y\] invalid/);
});
