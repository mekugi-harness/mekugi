import assert from "node:assert/strict";
import { afterEach, beforeEach, test } from "node:test";
import {
  activeAttachments,
  hostPathAttachment,
  labelAttachment,
  prepareAttachments,
  resolveDeferredPathAttachments,
  submissionAttachments,
  textUploadFrames,
  textUploadSnapshot,
  uploadLimit,
} from "./attachments.ts";

import { acpQueuedFiles, prepareAcpDraft } from "./acp-attachments.ts";
import { restoreInput } from "./restored-input.ts";

const originalFileReader = globalThis.FileReader;
let readers;
// A controllable FileReader boundary. Payloads come from actual File bytes;
// events remain held so cancellation and in-flight progress can be observed.
class Reader extends EventTarget {
  result = null;
  readAsDataURL(file) {
    this.file = file;
    readers.push(this);
  }
  readAsArrayBuffer(file) {
    this.buffer = true;
    this.readAsDataURL(file);
  }
  progress(loaded) {
    const event = new Event("progress");
    Object.defineProperty(event, "loaded", { value: loaded });
    this.dispatchEvent(event);
  }
  async finish() {
    const data = await this.file.arrayBuffer();
    this.result = this.buffer
      ? data
      : `data:${this.file.type};base64,${Buffer.from(data).toString("base64")}`;
    this.dispatchEvent(new Event("load"));
    this.dispatchEvent(new Event("loadend"));
  }
  abort() {
    this.dispatchEvent(new Event("abort"));
    this.dispatchEvent(new Event("loadend"));
  }
}
beforeEach(() => {
  readers = [];
  globalThis.FileReader = Reader;
});
afterEach(() => {
  globalThis.FileReader = originalFileReader;
});
const tick = () => new Promise((resolve) => setImmediate(resolve));

test("a reference keeps its selected bytes and provenance separate from uploads", async () => {
  const result = await prepareAttachments(
    [{ id: "selection", file: new File(["selected 日本語"], "output"), reference: "source.go" }],
    new AbortController().signal,
    () => {},
  );
  assert.equal(readers.length, 0);
  assert.deepEqual(result, [
    {
      source: "selection",
      name: "output",
      placeholder: "[Selected output]",
      path: "source.go",
      inline: true,
      data: "selected 日本語",
    },
  ]);
});

test("inline references follow moved markers, retain deleted bytes for undo and refuse duplicates", () => {
  const items = [
    { id: "reference", file: new File(["quoted"], "message"), reference: "" },
    { id: "file", path: "notes.md" },
  ];
  const text = "Why [Selected message] now?";
  assert.deepEqual(submissionAttachments("Why now?", items), [items[1]]);
  assert.deepEqual(activeAttachments("Why now?", items), [items[1]]);
  assert.deepEqual(activeAttachments(text, items), items);
  assert.deepEqual(submissionAttachments(text, items), items);
  assert.throws(() => submissionAttachments(text + " [Selected message]", items), /more than once/);
});

test("uploads and host paths each get a unique marker and only present markers are sent", () => {
  const upload = { id: "photo", file: new File(["photo"], "shot.png", { type: "image/png" }) };
  const file = { id: "file", path: "notes.md", fileReference: true };
  const photo = { ...upload, placeholder: labelAttachment(upload, "") };
  const notes = { ...file, placeholder: labelAttachment(file, "") };
  assert.equal(photo.placeholder, "[Image shot.png]");
  assert.equal(notes.placeholder, "@'notes.md'");
  assert.equal(labelAttachment(upload, photo.placeholder), "[Image shot.png 2]");
  assert.deepEqual(submissionAttachments(`see ${notes.placeholder}`, [photo, notes]), [notes]);
  assert.deepEqual(submissionAttachments("@notes.md.bak @'notes.md'.next", [notes]), [notes]);
  assert.deepEqual(activeAttachments("@notes.md.bak", [notes]), []);
  assert.deepEqual(activeAttachments("@'notes.md'#L1", [notes]), [notes]);
});

test("mixed File and path inputs retain order, bytes and cumulative progress", async () => {
  const progress = [];
  const result = prepareAttachments(
    [
      { id: "one", path: "before.txt" },
      { id: "two", file: new File(["hi"], "notes.txt", { type: "text/plain" }) },
      { id: "three", path: "middle.txt" },
      {
        id: "four",
        file: new File([new Uint8Array([0, 255, 1])], "photo.png", { type: "image/png" }),
      },
      { id: "five", path: "after.txt" },
    ],
    new AbortController().signal,
    (read, total) => progress.push([read, total]),
  );
  assert.equal(readers.length, 1, "read one file at a time");
  readers[0].progress(1);
  await readers[0].finish();
  await tick();
  assert.equal(readers.length, 2);
  readers[1].progress(1);
  await readers[1].finish();
  assert.deepEqual(await result, [
    { source: "path", path: "before.txt" },
    { source: "textUpload", name: "notes.txt", data: "hi" },
    { source: "path", path: "middle.txt" },
    { source: "upload", name: "photo.png", mime: "image/png", data: "AP8B" },
    { source: "path", path: "after.txt" },
  ]);
  assert.deepEqual(progress, [
    [0, 5],
    [1, 5],
    [2, 5],
    [3, 5],
    [5, 5],
  ]);
});

test("32 MiB total is admitted, excess is refused before reading", async () => {
  const controller = new AbortController();
  const boundary = new File([new Uint8Array(uploadLimit)], "boundary.png", { type: "image/png" });
  const progress = [];
  const result = prepareAttachments(
    [{ id: "one", file: boundary }],
    controller.signal,
    (read, total) => progress.push([read, total]),
  );
  assert.equal(readers.length, 1);
  assert.deepEqual(progress, [[0, 32 * 1024 * 1024]]);
  controller.abort();
  await assert.rejects(result, { name: "AbortError" });
  await assert.rejects(
    prepareAttachments(
      [
        { id: "one", file: boundary },
        { id: "two", file: new File(["x"], "excess.txt") },
      ],
      new AbortController().signal,
      () => assert.fail("oversized input must not report reading"),
    ),
    /32 MiB/,
  );
  assert.equal(readers.length, 1);
});

test("binary execution paths keep their editable marker after queue snapshotting", async () => {
  const path = "media/a clip.mov";
  const machine = { resource: async () => ({ mime: null, binary: true }) };
  const signal = new AbortController().signal;
  const item = await hostPathAttachment({ machine, thread: "t1" }, path, "f", signal);
  const placeholder = labelAttachment(item, "");
  assert.deepEqual(await prepareAttachments([{ ...item, placeholder }], signal, () => {}), [
    { source: "retained", input: { type: "localFile", path }, placeholder },
  ]);
  const draft = restoreInput({
    id: "queue",
    input: [
      { type: "text", text: placeholder, text_elements: [{ placeholder }] },
      { type: "file", name: path, url: "data:application/octet-stream;base64,AP8B" },
    ],
  });
  assert.equal(draft.items[0].placeholder, placeholder);
  assert.deepEqual(submissionAttachments("", draft.items), []);
});

test("ACP chooses advertised audio or embedded files and retains queue bytes", async () => {
  const signal = new AbortController().signal;
  const data = new Uint8Array([0, 255, 1]);
  const file = new File([data], "voice.wav", { type: "audio/wav" });
  const placeholder = "[File voice.wav]";
  const items = [{ file, id: "voice", placeholder }];
  const draft = prepareAcpDraft(placeholder, items, { audio: true, embeddedContext: true }, signal);
  await readers[0].finish();
  const { files } = await draft;
  assert.equal(files[0].type, "audio");
  assert.equal(files[0].data, "AP8B");
  const restored = acpQueuedFiles(files);
  assert.equal(restored[0].placeholder, placeholder);
  assert.deepEqual(new Uint8Array(await restored[0].file.arrayBuffer()), data);
  const resource = prepareAcpDraft(placeholder, restored, { embeddedContext: true }, signal);
  await readers[1].finish();
  assert.deepEqual((await resource).files[0].resource, {
    uri: "attachment://upload/voice.wav",
    mimeType: "audio/wav",
    blob: "AP8B",
  });
  const rejected = prepareAcpDraft(placeholder, items, {}, signal);
  await readers[2].finish();
  await assert.rejects(rejected, /does not accept/);
});

test("a QuickTime upload larger than the text limit survives queue editing byte for byte", async () => {
  const bytes = new Uint8Array(256 * 1024);
  bytes.set([0, 0, 0, 20, 102, 116, 121, 112, 113, 116]);
  const name = "IMG_5928 copy.mov";
  const file = new File([bytes], name, { type: "video/quicktime" });
  const placeholder = "[File " + name + "]";
  const ready = prepareAttachments(
    [{ id: "video", file, placeholder }],
    new AbortController().signal,
    () => {},
  );
  await readers[0].finish();
  const [upload] = await ready;
  assert.deepEqual(upload.input, {
    type: "file",
    name,
    url: "data:video/quicktime;base64," + Buffer.from(bytes).toString("base64"),
  });
  const draft = restoreInput({
    id: "queue",
    input: [
      {
        type: "text",
        text: placeholder,
        text_elements: [{ placeholder, byteRange: { start: 0, end: placeholder.length } }],
      },
      upload.input,
    ],
  });
  assert.equal(draft.items[0].file.size, bytes.length);
  assert.deepEqual(await prepareAttachments(draft.items, new AbortController().signal, () => {}), [
    upload,
  ]);
  assert.deepEqual(submissionAttachments("", draft.items), []);
});

test("binary uploads cannot become text and UTF-8 snapshots split only between characters", async () => {
  const file = new File([new Uint8Array([0, 255, 1])], "binary.dat");
  const binary = prepareAttachments(
    [{ id: "binary", file }],
    new AbortController().signal,
    () => {},
  );
  await readers[0].finish();
  assert.deepEqual(await binary, [
    {
      source: "retained",
      placeholder: undefined,
      input: { type: "file", name: "binary.dat", url: "data:application/octet-stream;base64,AP8B" },
    },
  ]);

  const text = "a".repeat(24 * 1024 - 1) + "界tail";
  const item = { source: "textUpload", name: "file.txt", data: text };
  const snapshot = textUploadSnapshot([item], "snapshot-id");
  const frames = textUploadFrames(snapshot);
  assert.equal(frames.length, 2);
  assert.ok(frames[1].endsWith("\n界tail"));
  assert.equal(frames.map((frame) => frame.slice(frame.indexOf("\n") + 1)).join(""), text);
  assert.throws(
    () => textUploadSnapshot([{ ...item, data: "x".repeat(192 * 1024) }], "too-large"),
    /192 KiB/,
  );
});

test("cancellation during reading prevents later files and pre-aborted paths are rejected", async () => {
  const controller = new AbortController();
  const result = prepareAttachments(
    [
      { id: "one", file: new File(["hi"], "first.txt") },
      { id: "two", file: new File(["later"], "second.txt") },
    ],
    controller.signal,
    () => {},
  );
  controller.abort();
  await assert.rejects(result, { name: "AbortError" });
  assert.equal(readers.length, 1);
  await assert.rejects(
    prepareAttachments([{ id: "path", path: "notes.txt" }], controller.signal, () => {}),
    { name: "AbortError" },
  );
});

test("new-workspace host paths defer probing until thread creation", async () => {
  const calls = [];
  const machine = {
    async resource(kind, params) {
      calls.push({ kind, params });
      if (params.body.path === "diagram.png") return { mime: "image/png" };
      if (params.body.path === "notes.md") return { mime: null };
      throw new Error("The attachment file is unavailable.");
    },
  };
  const signal = new AbortController().signal;

  const deferredImage = await hostPathAttachment(
    { machine, workspace: "/new/repo", deferUnadmitted: true },
    "diagram.png",
    "img-1",
    signal,
  );
  const deferredFile = await hostPathAttachment(
    { machine, workspace: "/new/repo", deferUnadmitted: true },
    "notes.md",
    "file-1",
    signal,
  );
  assert.equal(calls.length, 0, "deferred new-workspace paths must not issue threadless probes");
  assert.deepEqual(deferredImage, { id: "img-1", path: "diagram.png", deferred: true });
  assert.deepEqual(deferredFile, { id: "file-1", path: "notes.md", deferred: true });

  await assert.rejects(
    hostPathAttachment(
      { machine, workspace: "/new/repo", deferUnadmitted: true },
      "https://example.com/a.png",
      "bad-url",
      signal,
    ),
    /execution machine/,
  );

  const imagePlaceholder = labelAttachment(deferredImage, "");
  const filePlaceholder = labelAttachment(deferredFile, imagePlaceholder);
  const draftText = `Check ${imagePlaceholder} and ${filePlaceholder}`;
  const draftItems = [
    { ...deferredImage, placeholder: imagePlaceholder },
    { ...deferredFile, placeholder: filePlaceholder },
  ];

  const resolved = await resolveDeferredPathAttachments(
    { machine, thread: "thr-1" },
    draftText,
    draftItems,
    signal,
  );
  assert.equal(resolved.ok, true);
  assert.equal(resolved.text, "Check [Image diagram.png] and @'notes.md'");
  assert.deepEqual(resolved.items, [
    { id: "img-1", path: "diagram.png", placeholder: "[Image diagram.png]" },
    { id: "file-1", path: "notes.md", fileReference: true, placeholder: "@'notes.md'" },
  ]);
  assert.deepEqual(calls, [
    {
      kind: "attachment-image",
      params: { thread: "thr-1", body: { path: "diagram.png", workspace: undefined, probe: true } },
    },
    {
      kind: "attachment-image",
      params: { thread: "thr-1", body: { path: "notes.md", workspace: undefined, probe: true } },
    },
  ]);

  const missing = await hostPathAttachment(
    { machine, workspace: "/new/repo", deferUnadmitted: true },
    "../outside.png",
    "bad-1",
    signal,
  );
  const missingPlaceholder = labelAttachment(missing, "");
  const failed = await resolveDeferredPathAttachments(
    { machine, thread: "thr-1" },
    `See ${imagePlaceholder} and ${missingPlaceholder}`,
    [
      { ...deferredImage, placeholder: imagePlaceholder },
      { ...missing, placeholder: missingPlaceholder },
    ],
    signal,
  );
  assert.equal(failed.ok, false);
  assert.match(failed.error, /\.\.\/outside\.png: The attachment file is unavailable\./);
  assert.equal(failed.text, `See [Image diagram.png] and ${missingPlaceholder}`);
  assert.deepEqual(failed.items, [
    { id: "img-1", path: "diagram.png", placeholder: "[Image diagram.png]" },
    { id: "bad-1", path: "../outside.png", deferred: true, placeholder: missingPlaceholder },
  ]);

  calls.length = 0;
  const resent = await resolveDeferredPathAttachments(
    { machine, thread: "thr-1" },
    "Review this",
    [{ id: "bad-1", path: "../outside.png", deferred: true, placeholder: missingPlaceholder }],
    signal,
  );
  assert.equal(resent.ok, true);
  assert.equal(calls.length, 0, "deleted placeholder must not trigger a probe on resend");
  assert.equal(resent.text, "Review this");
  assert.deepEqual(resent.items, [
    { id: "bad-1", path: "../outside.png", deferred: true, placeholder: missingPlaceholder },
  ]);
});

test("tool error selection keeps its diagnostic payload and rejects orphaned [Selected message]", async () => {
  const diagnostic = "exec script failed: SyntaxError: Unexpected token '{'";
  const items = [
    {
      id: "err-sel",
      file: new File([diagnostic], "message"),
      reference: "",
      placeholder: "[Selected message]",
    },
  ];
  const text = "Explain [Selected message]";
  const active = submissionAttachments(text, items);
  assert.deepEqual(active, items);
  const prepared = await prepareAttachments(active, new AbortController().signal, () => {});
  assert.deepEqual(prepared, [
    {
      source: "selection",
      name: "message",
      placeholder: "[Selected message]",
      path: "",
      inline: true,
      data: diagnostic,
    },
  ]);

  assert.throws(
    () => submissionAttachments("Explain [Selected message]", []),
    /missing its selected content/,
  );
  assert.throws(
    () => submissionAttachments("Explain [Selected message] and [Selected message 2]", items),
    /\[Selected message 2\].*missing its selected content/,
  );
});

test("removing one queued file marker excludes just that file on resend", async () => {
  const files = [
    { source: "textUpload", name: "a.txt", data: "omit this" },
    { source: "textUpload", name: "b.txt", data: "keep".repeat(16000) },
  ];
  const draft = restoreInput({
    id: "queued",
    input: [
      {
        type: "text",
        text: "[File a.txt] [File b.txt]",
        text_elements: [{ placeholder: "[File a.txt]" }, { placeholder: "[File b.txt]" }],
      },
      { type: "text", text: textUploadSnapshot(files, "queued"), text_elements: [] },
    ],
  });
  const active = submissionAttachments("[File b.txt]", draft.items);
  assert.deepEqual(
    active.map((item) => item.placeholder),
    ["[File b.txt]"],
  );
  const ready = prepareAttachments(active, new AbortController().signal, () => {});
  await readers[0].finish();
  assert.deepEqual(await ready, [{ ...files[1], placeholder: "[File b.txt]" }]);
});
