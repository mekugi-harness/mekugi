import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import { test } from "node:test";

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith(".") || specifier.startsWith("file:")) {
      const url = new URL(specifier, context.parentURL);
      if (!/\.(?:ts|mjs|js)$/.test(url.pathname)) {
        const source = new URL(url.href + ".ts");
        if (existsSync(source)) specifier = source.href;
      }
    }
    return nextResolve(specifier, context);
  },
});

const {
  activeAttachments,
  attachmentOffsets,
  attachmentRanges,
  atomicAttachmentInput,
  selectionAppendix,
} = await import("./attachments.ts");
const { parseCommandLineRange, resolveCommandPath } = await import("./command.ts");
const { diffRows, diffWords, matchReviewedFile, workspacePath } = await import("./diff.ts");
const { userBlock } = await import("./markdown.ts");
const { questionReplySummary, questionReplyText, readQuestionReplies } =
  await import("./questions.ts");

// Deterministic seeded PRNG (Mulberry32) for reproducible property-based tests.
function makeRng(seed) {
  let state = seed >>> 0;
  return {
    nextU32() {
      state = (state + 0x6d2b79f5) >>> 0;
      let t = state;
      t = Math.imul(t ^ (t >>> 15), t | 1);
      t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
      return (t ^ (t >>> 14)) >>> 0;
    },
    int(min, max) {
      if (max <= min) return min;
      return min + (this.nextU32() % (max - min + 1));
    },
    bool(prob = 0.5) {
      return this.nextU32() / 0x100000000 < prob;
    },
    pick(items) {
      return items[this.nextU32() % items.length];
    },
    string(alphabet, minLen, maxLen) {
      const len = this.int(minLen, maxLen);
      let out = "";
      for (let i = 0; i < len; i++) out += alphabet[this.nextU32() % alphabet.length];
      return out;
    },
  };
}

function forAll(seed, cases, gen, prop) {
  const rng = makeRng(seed);
  for (let i = 0; i < cases; i++) {
    const sample = gen(rng);
    try {
      prop(sample, i);
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      throw new Error(
        "Property failed on case " +
          (i + 1) +
          "/" +
          cases +
          " (seed=" +
          seed +
          ") with counterexample=" +
          JSON.stringify(sample) +
          ": " +
          detail,
        { cause: error },
      );
    }
  }
}

const ALPHA = "abcdefghijklmnopqrstuvwxyz0123456789_-";
const PATH_CHARS = "abcdefghijklmnopqrstuvwxyz0123456789_-";

class MockTextArea extends EventTarget {
  constructor(value, start, end) {
    super();
    this.value = value;
    this.selectionStart = start;
    this.selectionEnd = end;
    this.selectionDirection = "none";
  }
  setSelectionRange(start, end, direction = "none") {
    this.selectionStart = start;
    this.selectionEnd = end;
    this.selectionDirection = direction;
  }
}

test("prop: attachmentOffsets and attachmentRanges return exact non-overlapping matches (1215045667, 464012940f)", () => {
  forAll(
    0x12150456,
    200,
    (rng) => {
      const placeholders = [];
      const count = rng.int(1, 4);
      for (let i = 0; i < count; i++) {
        placeholders.push("[file-" + i + "-" + rng.string(ALPHA, 2, 6) + ".txt]");
      }
      const parts = [];
      const chunks = rng.int(1, 8);
      for (let i = 0; i < chunks; i++) {
        if (rng.bool(0.5)) parts.push(rng.pick(placeholders));
        else parts.push(rng.string("abc def \t\n", 1, 8));
      }
      return { text: parts.join(" "), placeholders };
    },
    ({ text, placeholders }) => {
      const items = placeholders.map((placeholder, i) => ({
        id: "a" + i,
        placeholder,
        path: "/ws/f" + i + ".txt",
      }));
      for (const label of placeholders) {
        const offsets = attachmentOffsets(text, label);
        for (let i = 0; i < offsets.length; i++) {
          const at = offsets[i];
          assert.equal(text.slice(at, at + label.length), label);
          if (i > 0) assert.ok(at >= offsets[i - 1] + label.length);
        }
      }
      const ranges = attachmentRanges(text, items);
      for (const range of ranges) {
        const slice = text.slice(range.start, range.end);
        assert.ok(placeholders.includes(slice));
      }
    },
  );
});

test("prop: atomicAttachmentInput never splits a placeholder on edit or deletion (1215045667, 464012940f)", () => {
  const inputTypes = [
    "deleteContentBackward",
    "deleteContentForward",
    "deleteWordBackward",
    "deleteWordForward",
    "insertText",
  ];
  forAll(
    0x46401294,
    256,
    (rng) => {
      const p1 = "[Image " + rng.int(1, 9) + "]";
      const p2 = "[Ref " + rng.string(ALPHA, 2, 5) + "]";
      const prefix = rng.string("hello world ", 0, 10);
      const mid = rng.string("  \t ", 1, 5);
      const suffix = rng.string(" tail text", 0, 10);
      const value = prefix + p1 + mid + p2 + suffix;
      const a = rng.int(0, value.length);
      const b = rng.bool(0.6) ? a : rng.int(0, value.length);
      const start = Math.min(a, b);
      const end = Math.max(a, b);
      const inputType = rng.pick(inputTypes);
      return { value, start, end, inputType, placeholders: [p1, p2] };
    },
    ({ value, start, end, inputType, placeholders }) => {
      const field = new MockTextArea(value, start, end);
      const items = placeholders.map((placeholder, i) => ({
        id: "p" + i,
        placeholder,
        path: "/ws/p" + i,
      }));
      const action = atomicAttachmentInput(field, () => ({ text: field.value, items }));
      try {
        const ev = new Event("beforeinput");
        Object.defineProperty(ev, "isComposing", { value: false });
        Object.defineProperty(ev, "inputType", { value: inputType });
        field.dispatchEvent(ev);

        const ranges = attachmentRanges(value, items);
        const s = field.selectionStart;
        const e = field.selectionEnd;
        for (const r of ranges) {
          if (s === e) {
            assert.ok(s <= r.start || s >= r.end, "caret inside placeholder");
          } else {
            const disjoint = e <= r.start || s >= r.end;
            const covers = s <= r.start && e >= r.end;
            assert.ok(disjoint || covers, "selection partially splits placeholder");
          }
        }
      } finally {
        action.destroy();
      }
    },
  );
});

test("prop: activeAttachments retains exactly items whose placeholder appears in text (1215045667)", () => {
  forAll(
    0x12150457,
    200,
    (rng) => {
      const items = Array.from({ length: rng.int(1, 6) }, (_, i) => ({
        id: "id-" + i,
        placeholder: "[Attach-" + i + "-" + rng.string(ALPHA, 2, 5) + "]",
        path: "/ws/file-" + i + ".md",
      }));
      const included = items.filter(() => rng.bool(0.5));
      const text = included.map((it) => "pre " + it.placeholder + " post").join(" ");
      return { items, included, text };
    },
    ({ items, included, text }) => {
      const active = activeAttachments(text, items);
      assert.deepEqual(
        active.map((it) => it.id),
        included.map((it) => it.id),
      );
    },
  );
});

test("prop: userBlock preserves user text after blockquotes (b7399922f9)", () => {
  forAll(
    0xb7399922,
    200,
    (rng) => {
      const quoteLines = Array.from(
        { length: rng.int(1, 3) },
        () => "> " + rng.string(ALPHA + " ", 3, 20).trim(),
      );
      const token = "AFTER_" + rng.string(ALPHA, 4, 12);
      const sep = rng.pick(["\n", "\n\n", "\n\n\n"]);
      const text = quoteLines.join("\n") + sep + token;
      return { text, token };
    },
    ({ text, token }) => {
      const html = userBlock(text);
      assert.ok(html.includes(token), "Rendered HTML lost user text after blockquote");
      assert.ok(html.includes("<blockquote"), "Expected blockquote element");
    },
  );
});

test("prop: userBlock handles arbitrary UTF-8 byte spans safely without throwing (b7399922f9, 4f1a4fea9e)", () => {
  const encoder = new TextEncoder();
  forAll(
    0x4f1a4fea,
    200,
    (rng) => {
      const words = Array.from({ length: rng.int(2, 6) }, () =>
        rng.pick(["alpha", "beta", "日本語", "🚀rocket", "café", "x_y"]),
      );
      const text = words.join(" ");
      const byteLen = encoder.encode(text).length;
      const spanCount = rng.int(0, 5);
      const spans = Array.from({ length: spanCount }, () => ({
        Start: rng.int(0, byteLen + 2),
        End: rng.int(0, byteLen + 2),
        Kind: rng.int(0, 5),
      }));
      return { text, spans };
    },
    ({ text, spans }) => {
      const html = userBlock(text, spans);
      assert.equal(typeof html, "string");
      assert.ok(html.length > 0);
    },
  );
});

test("prop: diffRows preserves exact hunk coordinates and monotonic line numbers (83fb89e8c5)", () => {
  forAll(
    0x83fb89e8,
    200,
    (rng) => {
      const oldStart = rng.int(1, 500);
      const newStart = rng.int(1, 500);
      const ops = Array.from({ length: rng.int(1, 25) }, () => ({
        kind: rng.pick([" ", "+", "-"]),
        body: rng.string(ALPHA + " ()=;", 0, 20),
      }));
      const oldCount = ops.filter((o) => o.kind !== "+").length;
      const newCount = ops.filter((o) => o.kind !== "-").length;
      const diff = [
        "diff --git a/foo.ts b/foo.ts",
        "--- a/foo.ts",
        "+++ b/foo.ts",
        "@@ -" + oldStart + "," + oldCount + " +" + newStart + "," + newCount + " @@",
        ...ops.map((o) => o.kind + o.body),
      ].join("\n");
      return { diff, oldStart, newStart, ops };
    },
    ({ diff, oldStart, newStart, ops }) => {
      const rows = diffRows(diff);
      assert.equal(rows[0].kind, "hunk");
      let expectedOld = oldStart;
      let expectedNew = newStart;
      assert.equal(rows.length, ops.length + 1);
      for (let i = 0; i < ops.length; i++) {
        const row = rows[i + 1];
        const op = ops[i];
        assert.equal(row.text, op.body);
        if (op.kind === " ") {
          assert.equal(row.kind, "context");
          assert.equal(row.old, expectedOld++);
          assert.equal(row.new, expectedNew++);
        } else if (op.kind === "-") {
          assert.equal(row.kind, "remove");
          assert.equal(row.old, expectedOld++);
          assert.equal(row.new, undefined);
        } else {
          assert.equal(row.kind, "add");
          assert.equal(row.old, undefined);
          assert.equal(row.new, expectedNew++);
        }
      }
    },
  );
});

test("prop: diffWords spans are strictly in-bounds and non-overlapping (83fb89e8c5)", () => {
  forAll(
    0x83fb89e9,
    200,
    (rng) => {
      const tokens = ["const", "let", "foo", "bar", "baz", "123", "==", "!=", "+", "(", ")", " "];
      const mkLine = () => Array.from({ length: rng.int(1, 10) }, () => rng.pick(tokens)).join("");
      const removals = Array.from({ length: rng.int(1, 4) }, () => "-" + mkLine());
      const additions = Array.from({ length: rng.int(1, 4) }, () => "+" + mkLine());
      return (
        "@@ -1," +
        removals.length +
        " +1," +
        additions.length +
        " @@\n" +
        removals.join("\n") +
        "\n" +
        additions.join("\n") +
        "\n"
      );
    },
    (diff) => {
      const rows = diffRows(diff);
      const words = diffWords(rows);
      for (const [rowIdx, spans] of words.entries()) {
        const row = rows[rowIdx];
        assert.ok(row);
        let prevEnd = 0;
        for (const span of spans) {
          assert.ok(span.start >= prevEnd);
          assert.ok(span.end > span.start);
          assert.ok(span.end <= row.text.length);
          prevEnd = span.end;
        }
      }
    },
  );
});

test("prop: workspacePath avoids sibling prefix confusion and matchReviewedFile never suffix-matches unmatched absolute paths (83fb89e8c5, 78c7478a76)", () => {
  forAll(
    0x78c7478a,
    200,
    (rng) => {
      const rootName = rng.string(ALPHA, 2, 8);
      const workspace = "/home/user/" + rootName;
      const rel = rng.string(ALPHA, 2, 6) + "/" + rng.string(ALPHA, 2, 8) + ".ts";
      const sibling = "/home/user/" + rootName + "2/" + rel;
      const inside = workspace + "/" + rel;
      return { workspace, rel, sibling, inside };
    },
    ({ workspace, rel, sibling, inside }) => {
      assert.equal(workspacePath(inside, workspace), rel);
      assert.equal(workspacePath(inside, workspace + "/"), rel);
      assert.equal(workspacePath(sibling, workspace), sibling);

      const files = [{ path: inside }];
      assert.equal(matchReviewedFile(files, rel, workspace)?.path, inside);
      assert.equal(matchReviewedFile(files, "./" + rel, workspace)?.path, inside);
      assert.equal(matchReviewedFile(files, inside, workspace)?.path, inside);
      assert.equal(matchReviewedFile(files, sibling, workspace), undefined);
    },
  );
});

test("prop: questionReplyText and readQuestionReplies satisfy exact roundtrip (3eff9185c6)", () => {
  forAll(
    0x3eff9185,
    200,
    (rng) => {
      const count = rng.int(1, 6);
      const answers = [];
      for (let i = 1; i <= count; i++) {
        const id = "q" + i;
        const kind = rng.int(0, 2);
        if (kind === 0) {
          const choice = rng.int(1, 10);
          if (rng.bool(0.5)) answers.push({ id, choice, note: rng.string(ALPHA + " ", 1, 15) });
          else answers.push({ id, choice });
        } else if (kind === 1) {
          answers.push({ id, other: rng.string(ALPHA, 1, 15) });
        } else {
          answers.push({ id, skipped: true });
        }
      }
      return answers;
    },
    (answers) => {
      const encoded = questionReplyText(answers);
      const decoded = readQuestionReplies([{ type: "text", text: encoded }]);
      assert.deepEqual(decoded, answers);
      const summary = questionReplySummary(answers);
      assert.ok(summary.startsWith("Question answer: "));
    },
  );
});

test("prop: readQuestionReplies survives IDE context wrapper and selection appendix (3eff9185c6)", () => {
  forAll(
    0x3eff9186,
    200,
    (rng) => {
      const answers = Array.from({ length: rng.int(1, 4) }, (_, idx) => ({
        id: "q" + (idx + 1),
        choice: rng.int(1, 5),
      }));
      const ideNote = rng.string(ALPHA + " ", 3, 20);
      const selNote = rng.string(ALPHA + " ", 3, 20);
      return { answers, ideNote, selNote };
    },
    ({ answers, ideNote, selNote }) => {
      const body = questionReplyText(answers);
      const wrapped =
        "# Context from my IDE setup:\n" +
        ideNote +
        "\n## My request for Codex:\n" +
        body +
        selectionAppendix +
        selNote;
      const decoded = readQuestionReplies([{ type: "text", text: wrapped }]);
      assert.deepEqual(decoded, answers);
    },
  );
});

test("prop: readQuestionReplies rejects duplicate IDs, non-positive choices, and invalid IDs (3eff9185c6, 89a686ee3b)", () => {
  forAll(
    0x89a686ee,
    200,
    (rng) => {
      const mode = rng.int(0, 3);
      if (mode === 0) {
        const n = rng.int(1, 5);
        return [
          { id: "q" + n, choice: 1 },
          { id: "q" + n, choice: 2 },
        ];
      }
      if (mode === 1) {
        return [{ id: "q1", choice: -rng.int(0, 50) }];
      }
      if (mode === 2) {
        return [{ id: rng.pick(["q0", "x1", "", "1", "q-1"]), choice: 1 }];
      }
      return [{ id: "q1", other: rng.string(" \t\n", 0, 5) }];
    },
    (badAnswers) => {
      const text = "<question_answers>" + JSON.stringify(badAnswers) + "</question_answers>";
      assert.equal(readQuestionReplies([{ type: "text", text }]), undefined);
    },
  );
});

test("prop: parseCommandLineRange and resolveCommandPath maintain bounds and normalization (627a2b6b09, 78c7478a76)", () => {
  forAll(
    0x627a2b6b,
    200,
    (rng) => {
      const first = rng.int(1, 5000);
      const last = first + rng.int(0, 500);
      const sep = rng.pick(["-", ":"]);
      const dir = "/ws/" + rng.string(ALPHA, 2, 6);
      const seg1 = rng.string(PATH_CHARS, 2, 6);
      const seg2 = rng.string(PATH_CHARS, 2, 6);
      return { first, last, sep, dir, seg1, seg2 };
    },
    ({ first, last, sep, dir, seg1, seg2 }) => {
      const parsed = parseCommandLineRange(first + sep + last);
      assert.deepEqual(parsed, { first, last });
      if (last > first) {
        assert.equal(parseCommandLineRange(last + sep + first), undefined);
      }
      assert.equal(parseCommandLineRange("0" + sep + last), undefined);

      const resolved = resolveCommandPath(seg1 + "/./sub/../" + seg2 + ".rs", dir, "/ws");
      assert.equal(resolved, dir + "/" + seg1 + "/" + seg2 + ".rs");
      assert.ok(!resolved.includes("/./"));
      assert.ok(!resolved.includes("/../"));
    },
  );
});
