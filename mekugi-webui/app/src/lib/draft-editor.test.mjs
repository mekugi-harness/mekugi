import assert from "node:assert/strict";
import { test } from "bun:test";
import { redo, undo } from "prosemirror-history";
import { TextSelection } from "prosemirror-state";
import {
  createEditorState,
  docMatchesAtomicTokens,
  draftSchema,
  handleSmartPaste,
  isDocEmpty,
  looksLikeMarkdown,
  parseMarkdownToDoc,
  serializeDoc,
} from "./draft-editor";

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

test("selected skills parse into atomic nodes without altering unbound tokens", () => {
  const source = "Use $review then mention $review literally ";
  const skills = [{ start: 4, name: "review", path: "/skills/review/SKILL.md" }];
  const doc = parseMarkdownToDoc(source, [], skills);
  const serialized = serializeDoc(doc);
  assert.equal(serialized.text, source);

  const atoms = [];
  doc.descendants((node) => {
    if (node.type.name === "attachment") atoms.push(node.attrs);
  });
  assert.equal(atoms.length, 1);
  assert.equal(atoms[0].kind, "skill");
  assert.equal(atoms[0].label, "$review");
  assert.equal(atoms[0].colorClass, "text-accent");
  assert.equal(docMatchesAtomicTokens(doc, source, [], skills), true);
  assert.equal(docMatchesAtomicTokens(doc, source, [], []), false);
});

test("attachment placeholders with markdown punctuation and trailing spaces survive roundtrip", () => {
  const items = [
    { id: "file-1", path: "a*b*c.ts", fileReference: true, placeholder: "@'a*b*c.ts'" },
  ];
  const source = "Check @'a*b*c.ts' ";
  const doc = parseMarkdownToDoc(source, items);
  const serialized = serializeDoc(doc);
  assert.equal(serialized.text, source);
  let atomCount = 0;
  doc.descendants((node) => {
    if (node.type.name === "attachment") atomCount++;
  });
  assert.equal(atomCount, 1);
});

test("multiline blockquotes keep quote prefixes on hard breaks", () => {
  const source = "> line one\n> line two";
  const doc = parseMarkdownToDoc(source);
  assert.equal(serializeDoc(doc).text, source);
});

test("Backspace and Delete remove adjacent atomic tokens in one step", () => {
  const skills = [{ start: 3, name: "review", path: "/skills/review/SKILL.md" }];
  let state = createEditorState("hi $review", [], false, skills);
  // Cursor right after $review atom
  state = state.apply(
    state.tr.setSelection(TextSelection.create(state.doc, state.doc.content.size - 1)),
  );
  const keymapPlugin = state.plugins.find((p) => p.props.handleKeyDown);
  assert.ok(keymapPlugin);
  // Invoke Backspace via keydown on a minimal view-like shim
  const dispatch = (tr) => {
    state = state.apply(tr);
  };
  let handled = false;
  for (const plugin of state.plugins) {
    if (
      plugin.props.handleKeyDown?.(
        { state, dispatch },
        { key: "Backspace", keyCode: 8, preventDefault() {} },
      )
    ) {
      handled = true;
      break;
    }
  }
  assert.equal(handled, true);
  assert.equal(serializeDoc(state.doc).text, "hi ");

  // Delete right before an atomic skill removes only that token.
  let forwardState = createEditorState("hi $review tail", [], false, skills);
  const beforeSkillPos = serializeDoc(forwardState.doc).offsetToPos(3);
  forwardState = forwardState.apply(
    forwardState.tr.setSelection(TextSelection.create(forwardState.doc, beforeSkillPos)),
  );
  let forwardHandled = false;
  for (const plugin of forwardState.plugins) {
    if (
      plugin.props.handleKeyDown?.(
        { state: forwardState, dispatch: (tr) => (forwardState = forwardState.apply(tr)) },
        { key: "Delete", keyCode: 46, preventDefault() {} },
      )
    ) {
      forwardHandled = true;
      break;
    }
  }
  assert.equal(forwardHandled, true);
  assert.equal(serializeDoc(forwardState.doc).text, "hi  tail");
});

test("Backspace and Delete on plain text do not delete the whole text node", () => {
  let state = createEditorState("hello world", [], false);
  // Cursor at end of plain text: custom keymap must not swallow Backspace.
  state = state.apply(
    state.tr.setSelection(TextSelection.create(state.doc, state.doc.content.size - 1)),
  );
  const makeView = () => ({
    state,
    dispatch: (tr) => {
      state = state.apply(tr);
    },
    endOfTextblock: (dir) =>
      dir === "backward"
        ? state.selection.$from.parentOffset === 0
        : state.selection.$from.parentOffset === state.selection.$from.parent.content.size,
  });
  let handled = false;
  for (const plugin of state.plugins) {
    if (
      plugin.props.handleKeyDown?.(makeView(), {
        key: "Backspace",
        keyCode: 8,
        preventDefault() {},
      })
    ) {
      handled = true;
      break;
    }
  }
  assert.equal(handled, false);
  assert.equal(serializeDoc(state.doc).text, "hello world");

  // Cursor at start of plain text: custom keymap must not swallow Delete.
  state = state.apply(state.tr.setSelection(TextSelection.create(state.doc, 1)));
  handled = false;
  for (const plugin of state.plugins) {
    if (
      plugin.props.handleKeyDown?.(makeView(), {
        key: "Delete",
        keyCode: 46,
        preventDefault() {},
      })
    ) {
      handled = true;
      break;
    }
  }
  assert.equal(handled, false);
  assert.equal(serializeDoc(state.doc).text, "hello world");
});

function pressKey(state, key, keyCode) {
  let nextState = state;
  let handled = false;
  const view = {
    get state() {
      return nextState;
    },
    dispatch: (tr) => {
      nextState = nextState.apply(tr);
    },
  };
  for (const plugin of nextState.plugins) {
    if (plugin.props.handleKeyDown?.(view, { key, keyCode, preventDefault() {} })) {
      handled = true;
      break;
    }
  }
  return { state: nextState, handled };
}

test("a multi-file paste replaces the selection as one reversible edit", () => {
  const files = ["a", "b"].map((data) => new File([data], "img.png", { type: "image/png" }));
  let state = createEditorState("left replace right", [], false);
  state = state.apply(state.tr.setSelection(TextSelection.create(state.doc, 6, 13)));
  const view = {
    get state() {
      return state;
    },
    dispatch(tr) {
      state = state.apply(tr);
    },
  };
  const event = { clipboardData: { files, getData: () => "" }, preventDefault() {} };
  assert.equal(handleSmartPaste(view, event), true);
  const pasted = serializeDoc(state.doc);
  assert.equal(pasted.text, "left [Image img.png] [Image img.png 2] right");
  assert.equal(pasted.posToOffset(state.selection.from), pasted.text.indexOf(" right"));
  assert.equal(undo(state, view.dispatch), true);
  assert.equal(serializeDoc(state.doc).text, "left replace right");
  assert.equal(redo(state, view.dispatch), true);
  const restored = serializeDoc(state.doc);
  assert.equal(restored.attachments.get("[Image img.png]").file, files[0]);
  assert.equal(restored.attachments.get("[Image img.png 2]").file, files[1]);

  state = createEditorState("```\ncode\n```", [], false);
  state = state.apply(state.tr.setSelection(TextSelection.create(state.doc, 3)));
  assert.equal(handleSmartPaste(view, event), true);
  assert.equal(
    serializeDoc(state.doc).text,
    "```\ncode\n```\n\n[Image img.png] [Image img.png 2] ",
  );
});

test("pasting backtick inline code leaves caret outside the code mark", () => {
  let state = createEditorState("", [], false);
  const view = {
    get state() {
      return state;
    },
    dispatch: (tr) => {
      state = state.apply(tr);
    },
  };
  let prevented = false;
  const event = {
    defaultPrevented: false,
    preventDefault() {
      prevented = true;
      this.defaultPrevented = true;
    },
    clipboardData: {
      getData(type) {
        return type === "text/plain" ? "`foo`" : "";
      },
    },
  };
  const handled = handleSmartPaste(view, event);
  assert.equal(handled, true);
  assert.equal(prevented, true);
  assert.deepEqual(state.storedMarks, []);

  state = state.apply(state.tr.insertText(" bar"));
  assert.equal(serializeDoc(state.doc).text, "`foo` bar");
});

test("ArrowRight and ArrowLeft escape inline code mark boundaries", () => {
  let state = createEditorState("`foo`", [], false);
  // Move to end of inline code at end of paragraph.
  state = state.apply(
    state.tr.setSelection(TextSelection.create(state.doc, state.doc.content.size - 1)),
  );
  assert.equal(Boolean(draftSchema.marks.code.isInSet(state.selection.$from.marks())), true);

  // First ArrowRight clears the active code mark so typing continues as plain text.
  let res = pressKey(state, "ArrowRight", 39);
  assert.equal(res.handled, true);
  state = res.state;
  assert.deepEqual(state.storedMarks, []);

  // Second ArrowRight does not intercept once already outside the mark.
  res = pressKey(state, "ArrowRight", 39);
  assert.equal(res.handled, false);

  state = state.apply(state.tr.insertText(" tail"));
  assert.equal(serializeDoc(state.doc).text, "`foo` tail");

  // Inside the code mark (between 'f' and 'o'), ArrowRight must not intercept.
  state = state.apply(state.tr.setSelection(TextSelection.create(state.doc, 2)));
  res = pressKey(state, "ArrowRight", 39);
  assert.equal(res.handled, false);

  // At start of block before inline code, ArrowLeft escapes the code mark.
  state = state.apply(state.tr.setSelection(TextSelection.create(state.doc, 1)));
  res = pressKey(state, "ArrowLeft", 37);
  assert.equal(res.handled, true);
  state = res.state;
  assert.deepEqual(state.storedMarks, []);
  state = state.apply(state["tr"].insertText("head "));
  assert.equal(serializeDoc(state.doc).text, "head `foo` tail");
});

test("native paste of inline code clears trailing mark and emits boundary caret widget", () => {
  let state = createEditorState("", [], false);
  const codeNode = draftSchema.text("foo", [draftSchema.marks.code.create()]);
  const pasteTr = state.tr.replaceSelectionWith(codeNode, false).setMeta("uiEvent", "paste");
  state = state.apply(pasteTr);
  assert.deepEqual(state.storedMarks, []);

  const decoPlugin = state.plugins.find((p) => p.props.decorations);
  assert.ok(decoPlugin);
  const decos = decoPlugin.props.decorations(state);
  assert.ok(decos);
  assert.equal(decos.find().length, 1);

  // Moving back inside the code mark clears the boundary widget.
  state = state.apply(state.tr.setSelection(TextSelection.create(state.doc, 2)));
  assert.equal(decoPlugin.props.decorations(state), null);
});
