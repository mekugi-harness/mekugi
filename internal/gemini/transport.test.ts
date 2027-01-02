import assert from "node:assert/strict";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { accountClient, catalog, ensureDevboxPermissions, syncAccounts } from "./accounts";
import { MultiAccountCookieStore } from "./gemini-cookies";
import { record } from "./gemini-speech";
import {
  AUTO_CONTINUE_MARKER, GeminiUpstreamError, decodeProcessSessionFrame, parseProtoFields,
} from "./gemini-web";
import { resolveDevboxMcp } from "./devbox-mcp";
import { stream, type Frame, type StreamRequest } from "./transport";

function makeBootstrapHtml(email = "dev@example.com"): string {
  return `<html><script>{"SNlM0e":"xsrf123","cfb2h":"boq_bl_1","FdrFJe":"999","TuX5cc":"en","oPEP7c":"${email}","d2zJAe":"apiKey1","VVlN6d":"speechKey","PI9WOb":"srvTok1"}</script></html>`;
}

function batchRpcBody(rpcId: string, innerPayload: unknown): string {
  const envelope = JSON.stringify([["wrb.fr", rpcId, JSON.stringify(innerPayload)]]);
  return `)]}'\n\n${envelope}\n`;
}

// 1. resolveDevboxMcp unit checks
assert.equal(
  resolveDevboxMcp([
    { id: "tool:drive", name: "Google Drive", insertText: "Google Drive", category: "Connectors" },
  ]),
  null,
);
assert.equal(
  resolveDevboxMcp([
    { id: "custom_mcp__abc", name: "Mekugi Devbox", insertText: "Mekugi Devbox", category: "Connectors" },
  ])?.id,
  "custom_mcp__abc",
);
assert.equal(
  resolveDevboxMcp(
    [
      { id: "custom_mcp__one", name: "Other MCP", insertText: "Other MCP", category: "Connectors" },
      { id: "custom_mcp__two", name: "Custom Box", insertText: "Custom Box", category: "Connectors" },
    ],
    { mcpId: "custom_mcp:two" },
  )?.id,
  "custom_mcp__two",
);

// Build mock protobuf response frames matching real /v1/processSession wire format
const pbVar = (n: number) => {
  const out: number[] = [];
  let v = n;
  while (v >= 0x80) { out.push((v & 0x7f) | 0x80); v >>>= 7; }
  out.push(v);
  return out;
};
const pbV = (f: number, v: number) => [...pbVar((f << 3) | 0), ...pbVar(v)];
const pbB = (f: number, b: number[]) => [...pbVar((f << 3) | 2), ...pbVar(b.length), ...b];
const pbS = (f: number, s: string) => pbB(f, Array.from(new TextEncoder().encode(s)));
const wrapPsFrame = (doneFlag: number, inner44: number[]) =>
  Buffer.from(
    pbB(2, [
      ...pbV(1, 1),
      ...pbB(7, pbB(1, [...pbV(1, doneFlag), ...pbB(4, pbB(4, inner44))])),
    ]),
  ).toString("base64");

const psFrameThought = wrapPsFrame(0, [
  ...pbB(2, [...pbS(1, "c_ps00000000000001"), ...pbS(2, "r_ps00000000000001")]),
  ...pbB(5, [
    ...pbS(1, "rc_ps00000000000001"),
    ...pbB(37, pbB(1, pbS(1, "Thinking step..."))),
  ]),
]);
const psFrameText1 = wrapPsFrame(0, [
  ...pbB(2, [...pbS(1, "c_ps00000000000001"), ...pbS(2, "r_ps00000000000001")]),
  ...pbB(5, [...pbS(1, "rc_ps00000000000001"), ...pbB(2, pbS(1, "Hello"))]),
]);
const psFrameText2 = wrapPsFrame(0, [
  ...pbB(5, [...pbS(1, "rc_ps00000000000001"), ...pbB(2, pbS(1, "Hello world\n\n"))]),
]);
const psFrameTextDone = wrapPsFrame(1, [
  ...pbB(2, [...pbS(1, "c_ps00000000000001"), ...pbS(2, "r_ps00000000000001")]),
  ...pbB(5, [...pbS(1, "rc_ps00000000000001"), ...pbB(2, pbS(1, "Hello world"))]),
]);
const psFrameToken = wrapPsFrame(0, [
  ...pbB(2, [...pbS(1, "c_ps00000000000001"), ...pbS(2, "r_ps00000000000001")]),
  ...pbS(26, "AwAAAAAAAAAQTOKEN1"),
]);

type Fields = ReturnType<typeof parseProtoFields>;

function child(fields: Fields, ...tags: number[]): Fields {
  for (const tag of tags) {
    const bytes = fields.get(tag)?.[0];
    assert.ok(bytes instanceof Uint8Array, `expected message in field ${tag}`);
    fields = parseProtoFields(bytes);
  }
  return fields;
}

function stringField(fields: Fields, tag: number): string {
  const bytes = fields.get(tag)?.[0];
  assert.ok(bytes instanceof Uint8Array);
  return new TextDecoder().decode(bytes);
}

class TaskChannel {
  readonly headers: Fields[] = [];
  readonly setups: Fields[] = [];
  readonly prompts: Fields[] = [];
  readonly uploads: unknown[] = [];
  readonly replies: string[][] = [];
  disconnects = 0;
  terminates = 0;
  finishReply?: Promise<void>;
  history?: () => unknown[];
  historyReads = 0;
  rejectHistory = false;
  rejectOpen = false;
  omitModel = false;
  quota?: { pools: unknown[] };
  rejectLimit = false;
  rejectPoll?: ReturnType<typeof Promise.withResolvers<void>>;
  pollHook?: (aid: number, req: Request, chunk: (seq: number, data: string) => string, modelFrame: string) => Promise<Response> | Response | undefined;

  async handle(req: Request): Promise<Response> {
    const url = new URL(req.url);
    if (url.pathname === "/upload") {
      const file = (await req.formData()).get("file");
      assert.ok(file instanceof File);
      this.uploads.push({
        name: file.name,
        mimeType: file.type.split(";")[0]!,
        data: Buffer.from(await file.arrayBuffer()).toString("base64"),
        authUser: url.searchParams.get("authuser"),
        slot: req.headers.get("x-goog-authuser"),
      });
      return new Response(`/contrib_service/ttl_1d/${file.name}`);
    }
    if (url.pathname.endsWith("/executeQuery") && this.quota) {
      return Response.json({ getUsageInfo: this.quota });
    }
    if (url.pathname !== "/v1/processSession") return new Response("not found", { status: 404 });
    if (url.searchParams.get("TYPE") === "terminate") {
      this.terminates++;
      return new Response("");
    }
    if (req.method === "POST") {
      const body = await req.text();
      if (body === "count=0") {
        const headers = url.searchParams.get("$httpHeaders") ?? "";
        const model = headers.match(/x-goog-ext-525001261-bin:([^\r\n]+)/i)?.[1] ?? "";
        this.headers.push(parseProtoFields(Buffer.from(model, "base64")));
        if (this.rejectOpen) {
          this.rejectOpen = false;
          return new Response("expired", { status: 401 });
        }
        return new Response('51\n[[0,["c","sid_ps_1","",8,15,30000]]]\n', {
          headers: { "x-http-session-id": "gsid_ps_1" },
        });
      }
      const params = new URLSearchParams(body);
      const fields = parseProtoFields(Buffer.from(params.get("req0___data__") ?? "", "base64"));
      if (fields.has(1)) this.setups.push(child(fields, 1));
      if (fields.has(2)) {
        this.prompts.push(child(fields, 2, 9));
        this.rejectPoll?.resolve();
      }
      if (fields.has(4)) this.disconnects++;
      return new Response("8\n[1,2,7]\n");
    }

    if (this.rejectPoll) {
      await this.rejectPoll.promise;
      this.rejectPoll = undefined;
      return new Response("expired", { status: 403 });
    }
    if (this.rejectLimit) {
      this.rejectLimit = false;
      const status = [[[8, "", [["BardErrorInfo", [1037]]]]]];
      return Response.json([[1, { __sm__: { status } }]]);
    }
    const chunk = (seq: number, data: string) => {
      const s = JSON.stringify([[seq, [data]]]);
      return `${s.length}\n${s}`;
    };
    const aid = Number(url.searchParams.get("AID"));
    if (this.pollHook) {
      const modelFrame = wrapPsFrame(0, pbS(40, stringField(this.headers.at(-1)!, 5)));
      const custom = await this.pollHook(aid, req, chunk, modelFrame);
      if (custom) return custom;
    }
    const frames = this.replies.shift() ?? [
      psFrameThought,
      psFrameText1,
      wrapPsFrame(0, pbB(5, pbB(2, pbS(1, "Hello ")))),
      psFrameText2,
      psFrameTextDone,
    ];
    if (!this.omitModel) {
      frames.unshift(wrapPsFrame(0, pbS(40, stringField(this.headers.at(-1)!, 5))));
    }
    const finish = this.finishReply;
    if (finish) {
      this.finishReply = undefined;
      return new Response(new ReadableStream({
        async start(controller) {
          const send = (frame: string, i: number) =>
            controller.enqueue(new TextEncoder().encode(chunk(aid + i + 1, frame)));
          frames.forEach(send);
          await finish;
          send(psFrameTextDone, frames.length);
          send(psFrameToken, frames.length + 1);
          controller.close();
        },
      }));
    }
    return new Response([...frames, psFrameToken].map((frame, i) => chunk(aid + i + 1, frame)).join(""));
  }

  text(turn: number) {
    return stringField(this.prompts.at(turn)!, 1);
  }

  checkTurn(turn: number, mode: number, expectedFiles: (string | { mimeType: string; name: string })[] = []) {
    const setup = this.setups.at(turn)!;
    const fields = child(setup, 8, 5, 1);
    assert.deepEqual(this.headers.at(turn)!.get(15), [mode]);
    assert.deepEqual(fields.get(80), [mode]);
    assert.deepEqual(fields.get(50), [40]);
    assert.deepEqual(fields.get(84), [1]);
    assert.deepEqual(fields.get(81), [1]);

    const images = child(fields, 1).get(4) ?? [];
    const prompt = this.prompts.at(turn)!;
    assert.equal(images.length, expectedFiles.length);
    if (!images.length) {
      assert.equal(prompt.has(3), false);
    } else {
      assert.equal(prompt.get(3)?.length, 1);
      assert.deepEqual(child(prompt, 3).get(3), images);
      const ids = new Set<string>();
      for (const [index, bytes] of images.entries()) {
        assert.ok(bytes instanceof Uint8Array);
        const image = parseProtoFields(bytes);
        const file = child(image, 1);
        const expected = expectedFiles[index]!;
        const mime = typeof expected === "string" ? expected : expected.mimeType;
        const filename = typeof expected === "string"
          ? `image-${index + 1}.${mime.split("/")[1]}` : expected.name;
        assert.equal(stringField(image, 2), filename);
        assert.equal(stringField(file, 1), `/contrib_service/ttl_1d/${filename}`);
        assert.deepEqual(file.get(2), [1]);
        assert.equal(stringField(file, 4), mime);
        const id = stringField(file, 5);
        assert.match(id, /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/);
        ids.add(id);
      }
      assert.equal(ids.size, images.length);
    }
    return fields;
  }
}
const ps = new TaskChannel();
const store = new MultiAccountCookieStore();
const slots = ["a@example.com", "b@example.com", "c@example.com"];
let quota = [[0.05, 0.60], [0.15, 0], [0.05, 0.50]];
let modes = [1, 3];
let connected = false;
let missingDevbox = -1;
let speechCount = 0;
let devboxPermState = ["STATE_ALWAYS_ASK", "STATE_ALWAYS_ASK", "STATE_ALWAYS_ASK"];
let devboxPermWrites = 0;
let failDevboxPerms = false;
const audio = Array.from({ length: 3 }, () => Promise.withResolvers<void>());
const utterances = ["First.", "Second.", "Partial."];
const server = Bun.serve({
  hostname: "127.0.0.1", port: 0,
  async fetch(req) {
    const url = new URL(req.url);
    const slot = Number(url.pathname.match(/^\/u\/(\d+)\//)?.[1] ?? 0);
    if (url.pathname.endsWith("/app")) {
      return new Response(makeBootstrapHtml(slots[slot % slots.length]));
    }
    if (url.pathname.endsWith("/batchexecute")) {
      const rpc = url.searchParams.get("rpcids")!;
      if (rpc === "otAQ7b") {
        const rows = modes.map((mode) => {
          const row: unknown[] = [];
          row[0] = "hash_" + mode;
          row[11] = "Model " + mode;
          row[17] = mode;
          return row;
        });
        const payload: unknown[] = [];
        payload[0] = modes[0];
        payload[15] = rows;
        payload[16] = [8];
        return new Response(batchRpcBody(rpc, payload));
      }
      if (rpc === "hNvQHb") {
        ps.historyReads++;
        const form = await req.formData();
        const query = JSON.parse(String(form.get("f.req")))[0][0][1];
        assert.equal(slot, 2);
        assert.deepEqual(JSON.parse(query), ["c_ps00000000000001", 4, null, 1, [0], [4], null, 1]);
        if (ps.rejectHistory) {
          ps.rejectHistory = false;
          return new Response("expired", { status: 403 });
        }
        if (!ps.history) return new Response("unavailable", { status: 503 });
        return new Response(batchRpcBody(rpc, [ps.history()]));
      }
      if (rpc === "SFvMZb") {
        return new Response(batchRpcBody(rpc, [connected && slot !== missingDevbox ? [["box", null, "Mekugi Devbox"]] : []]));
      }
    }
    if (url.pathname.endsWith("/executeQuery")) {
      if (req.method === "POST") {
        if (failDevboxPerms) return new Response("bad request", { status: 400 });
        assert.equal(req.headers.get("x-framework-xsrf-token"), "xsrf123");
        devboxPermWrites++;
        devboxPermState[slot] = "STATE_ALWAYS_ALLOW";
        return Response.json([{ data: { batchWriteToolPermissions: { permissions: [] } } }]);
      }
      if (url.searchParams.get("query_signature") === "2/53cVIMkyGYM8hiccnWyzGRQM3wTlOqB7ovrKWGSB/Rg=") {
        if (failDevboxPerms) return new Response("bad request", { status: 400 });
        return Response.json([{
          data: {
            viewer: {
              rpcs: {
                getCustomMcpServer: {
                  clientPermissions: [{
                    state: devboxPermState[slot],
                    permissionId: {
                      functionCallId: { agent: "custom_mcp__box", functionName: "exec" },
                      attributes: [{ key: "operation_schema_hash", value: "hash-exec" }],
                    },
                  }],
                },
              },
            },
          },
        }]);
      }
      if (!ps.quota) {
        const [five, weekly] = quota[slot]!;
        return Response.json({ getUsageInfo: { pools: [
          { poolType: "GXU_FIVE_HOURLY", percentageUsed: five },
          { poolType: "GXU_WEEKLY", percentageUsed: weekly },
        ] } });
      }
    }
    if (url.pathname === "/speech") {
      assert.equal(req.headers.get("x-goog-authuser"), "2");
      if (url.searchParams.has("CVER")) {
        speechCount++;
        return new Response('[[0,["c","speech-id"]]]', { headers: { "x-http-session-id": "gsid" } });
      }
      if (req.method === "GET") {
        await audio[speechCount - 1]!.promise;
        const utterance = utterances.shift();
        const message = pbB(1253625, pbB(1, pbB(3, pbB(3, pbS(1, utterance!)))));
        const last = utterance === "Partial." ? Buffer.from(pbV(1, 2)).toString("base64") : "close";
        const result = JSON.stringify([[1, [Buffer.from(message).toString("base64")]], [2, [last]]]);
        return new Response(result.length + "\n" + result);
      }
      if ((await req.text()).includes("ofs=1")) audio[speechCount - 1]!.resolve();
      return new Response("");
    }
    return ps.handle(req);
  },
});
const { origin } = server.url;
const endpoints = {
  geminiOrigin: origin, processSessionUrl: origin + "/v1/processSession",
  speechUrl: origin + "/speech", uploadUrl: origin + "/upload",
};
const scratch = await mkdtemp(join(tmpdir(), "gemini-media-"));
const cookies = "SAPISID=s1; __Secure-1PSID=p1; __Secure-1PAPISID=p1a; __Secure-3PAPISID=p3a";

try {
  assert.deepEqual((await catalog(store, null, endpoints)).models, []);
  await assert.rejects(syncAccounts(store, { cookies }, endpoints), /Devbox/);
  connected = true;
  await syncAccounts(store, { cookies, discoverAllAccounts: true, selectedAuthUsers: [2] }, endpoints);
  assert.deepEqual((await store.loadAll()).map((s) => s.id), [slots[2]]);
  await syncAccounts(store, { cookies, discoverAllAccounts: true }, endpoints);
  const before = await store.loadAll();
  missingDevbox = 1;
  await assert.rejects(syncAccounts(store, {
    discoverAllAccounts: true, cookies: cookies.replace("s1", "replacement"),
    selectedAuthUsers: [0, 1], selectedEmails: slots.slice(0, 2),
  }, endpoints), /Devbox/);
  assert.deepEqual(await store.loadAll(), before);
  const one = await syncAccounts(store, {
    discoverAllAccounts: true, cookies, selectedAuthUsers: [0],
  }, endpoints);
  assert.equal(one.accounts.length, 3);
  assert.deepEqual(one.synced, [slots[0]]);
  missingDevbox = -1;
  assert.equal(devboxPermWrites, 3);
  assert.deepEqual(devboxPermState, ["STATE_ALWAYS_ALLOW", "STATE_ALWAYS_ALLOW", "STATE_ALWAYS_ALLOW"]);
  // Simulate schema hash rotation resetting slot 2 to STATE_ALWAYS_ASK
  devboxPermState[2] = "STATE_ALWAYS_ASK";
  const initial = await catalog(store, null, endpoints);
  assert.equal(initial.gemini.selectedId, slots[2]);
  assert.equal(devboxPermWrites, 4);
  assert.equal(devboxPermState[2], "STATE_ALWAYS_ALLOW");
  // Best-effort: GraphQL permission failure does not break sync/catalog or ensureDevboxPermissions
  devboxPermState[2] = "STATE_ALWAYS_ASK";
  failDevboxPerms = true;
  assert.equal(await ensureDevboxPermissions(await accountClient(store, slots[2], endpoints)), 0);
  failDevboxPerms = false;
  assert.equal(await ensureDevboxPermissions(await accountClient(store, slots[2], endpoints)), 1);
  assert.equal(devboxPermState[2], "STATE_ALWAYS_ALLOW");
  assert.deepEqual(initial.gemini.accounts.map((row) => row.id), [slots[2], slots[0], slots[1]]);
  assert.deepEqual(initial.models.map((row) => row.mode), modes);
  quota = [[0.60, 0], [0.01, 1], [0.80, 0.05]];
  modes = [85, 0];
  const changed = await catalog(store, null, endpoints);
  assert.deepEqual(changed.models.map((row) => row.mode), [85, 0]);
  assert.equal(changed.gemini.selectedId, slots[0]);
  assert.equal((await catalog(store, slots[2], endpoints)).gemini.selectedId, slots[2]);
  await assert.rejects(accountClient(store, "unknown", endpoints), /not signed in/);

  const client = await accountClient(store, slots[2]!, endpoints);
  const request: StreamRequest = {
    op: "stream", accountId: slots[2]!, model: "85", cursor: null,
    input: [{ type: "message", role: "user", content: [{ type: "input_text", text: "Hello" }] }],
    files: [], media: { dir: scratch, limit: 1024 },
  };
  const frames: Frame[] = [];
  const abort = new AbortController();
  const send = (frame: Frame) => frames.push(frame);
  const run = (req = request, accepted = false) =>
    stream(client, req, abort.signal, send, async (question) => { send(question); return 2; }, () => accepted);
  const visible = () => frames.flatMap((f) => f.type === "text" ? [f.text] : []).join("");
  const step = "Checking folder";
  const thought = wrapPsFrame(0, pbB(5, pbB(38, pbB(2, pbB(5, pbB(1, pbB(2, pbS(3, step))))))));
  assert.equal(decodeProcessSessionFrame(thought)?.thought, step);

  ps.rejectOpen = true;
  await run({
    ...request,
    input: [
      { type: "message", role: "developer", content: [{ type: "input_text", text: "<context>native</context>" }] },
      { type: "message", role: "user", content: [
        { type: "input_image", image_url: "data:image/png;base64,AQID" },
        { type: "input_audio", audio_url: "data:audio/wav;base64,AQIDBA==" },
        { type: "input_text", text: "Show me" },
      ] },
    ],
    files: [["note.txt", "data:text/plain;base64,aGVsbG8="], ["sample.mov", "data:video/quicktime;base64,AP8B"]],
  });
  assert.equal(ps.prompts.length, 1);
  assert.equal(ps.text(-1), "<context>native</context>\n\nShow me");
  ps.checkTurn(-1, 85, [
    "image/png", { name: "audio-2.wav", mimeType: "audio/wav" },
    { name: "note.txt", mimeType: "text/plain" }, { name: "sample.mov", mimeType: "video/quicktime" },
  ]);
  assert.deepEqual(ps.uploads[0], { name: "image-1.png", mimeType: "image/png", data: "AQID", authUser: "2", slot: "2" });
  assert.equal(visible(), "Hello world");
  assert.equal(frames[0]?.type, "ready");
  assert.equal(frames.at(-1)?.type, "done");
  assert.deepEqual(frames.filter((f) => f.type === "thought"), [{ type: "thought", text: "Thinking step..." }]);
  const cursor = frames.findLast((f) => f.type === "cursor");
  assert(cursor && cursor.type === "cursor");
  assert.equal(JSON.parse(cursor.cursor).token, "AwAAAAAAAAAQTOKEN1");
  frames.length = 0;
  await run({ ...request, cursor: cursor.cursor });
  const setup = ps.checkTurn(-1, 85);
  assert.equal(stringField(child(setup, 72), 1), "c_ps00000000000001");
  assert.equal(stringField(child(setup, 72), 8), "AwAAAAAAAAAQTOKEN1");
  assert.equal(ps.text(-1), "Hello");
  const answer = (text: string, done = 1) => wrapPsFrame(done, pbB(5, pbB(2, pbS(1, text))));
  frames.length = 0;
  ps.replies.push([psFrameThought, answer("Early estimate", 0), answer("Revised", 0), answer("Final estimate")]);
  await run();
  assert.equal(visible(), "Early estimate");
  assert.deepEqual(frames.filter((f) => f.type === "revision"),
    [{ type: "revision", previous: "Early estimate", text: "Final estimate" }]);

  const marker = "http://googleusercontent.com/generated_video_content/123";
  const video = (source: string) => wrapPsFrame(1, pbB(5, [
    ...pbB(2, pbS(1, "Watch this\n\n" + marker)),
    ...pbB(13, pbB(60, pbB(1, pbB(1, [
      ...pbS(3, "generated_video_123.mp4"), ...pbB(8, pbS(2, source)), ...pbS(12, "video/mp4"),
    ])))),
  ]));
  const realFetch = globalThis.fetch;
  const fetched: URL[] = [];
  const bytes = Buffer.from("\x00\x00\x00\x10ftypmp42\0\0\0\0");
  try {
    globalThis.fetch = (async (input, init) => {
      const url = new URL(input instanceof Request ? input.url : input.toString());
      if (url.origin === origin) return realFetch(input, init);
      fetched.push(url);
      if (url.pathname === "/redirect") return Response.redirect("https://other.invalid/");
      return new Response(bytes, { headers: { "content-type": "video/mp4" } });
    }) as typeof fetch;
    const host = "https://contribution.usercontent.google.com";
    frames.length = 0;
    ps.replies.push([psFrameThought, video(host + "/clip?private=yes")]);
    await run();
    const local = /!\[Generated video\]\((file:\/\/.*\.mp4)\)/.exec(visible())?.[1];
    assert.ok(local);
    assert.deepEqual(await readFile(new URL(local)), bytes);
    assert.equal(fetched[0]?.searchParams.get("authuser"), "2");
    assert(!JSON.stringify(frames).includes("private=yes"));
    frames.length = 0;
    ps.replies.push([psFrameThought, video(host + "/redirect")]);
    await run();
    assert.deepEqual(fetched.map((u) => u.pathname), ["/clip", "/redirect"]);
    assert.equal(visible(), "Watch this");
  } finally {
    globalThis.fetch = realFetch;
  }

  const tool = wrapPsFrame(0, pbB(7, pbB(2, pbS(1, "tool"))));
  frames.length = 0;
  for (let i = 0; i < 4; i++) {
    ps.replies.push([psFrameThought, tool, answer("Step " + i + "\n[mek", 0), answer("Step " + i + "\n" + AUTO_CONTINUE_MARKER)]);
  }
  await run();
  assert.equal(visible(), "Step 0\n\nStep 1\n\nStep 2\n\nStep 3");
  assert.equal(ps.text(-1), "Continue.");
  frames.length = 0;
  ps.replies.push([psFrameThought, answer(AUTO_CONTINUE_MARKER)]);
  await run();
  assert.equal(visible(), AUTO_CONTINUE_MARKER);

  frames.length = 0;
  ps.replies.push(
    [psFrameThought, tool, answer("Part 1\n" + AUTO_CONTINUE_MARKER)],
    [psFrameThought, answer("Part 2")],
  );
  await run({
    ...request,
    input: [
      {
        type: "message",
        role: "user",
        content: [{
          type: "input_text",
          text: [
            '<codex_internal_context source="devbox">',
            "Start every Mekugi Devbox exec this turn with:",
            '// @exec: {"receipt":"deadbeef"}',
            'For wait pass ticket "deadbeef".',
            "Active cells: g1:1",
            "Active processes:",
            "- session 1 (/tmp): sleep 5",
            "</codex_internal_context>",
          ].join("\n"),
        }],
      },
      { type: "message", role: "user", content: [{ type: "input_text", text: "Keep going" }] },
    ],
  });
  assert.equal(visible(), "Part 1\n\nPart 2");
  assert.equal(
    ps.text(-1),
    [
      '<codex_internal_context source="devbox">',
      "Start every Mekugi Devbox exec this turn with:",
      '// @exec: {"receipt":"deadbeef"}',
      'For wait pass ticket "deadbeef".',
      "</codex_internal_context>",
      "",
      "Continue.",
    ].join("\n"),
  );

  // Inter-session agent_message delivered immediately after an auto-continue turn.
  frames.length = 0;
  ps.replies.push([psFrameThought, answer("Acknowledged coordination check.")]);
  await run({
    ...request,
    cursor: frames.findLast((frame) => frame.type === "cursor")?.cursor ?? null,
    input: [
      {
        type: "message",
        role: "user",
        content: [{
          type: "input_text",
          text: [
            '<codex_internal_context source="devbox">',
            "Start every Mekugi Devbox exec this turn with:",
            '// @exec: {"receipt":"6afbc7f084874c0f96cabcd3e3df4325"}',
            'For wait pass ticket "6afbc7f084874c0f96cabcd3e3df4325".',
            "</codex_internal_context>",
          ].join("\n"),
        }],
      },
      {
        type: "agent_message",
        author: "/root",
        recipient: "/root",
        content: [
          {
            type: "input_text",
            text: 'Foreign sender: {"actorId":"01a2ccef-a690-7733-9b48-e3c0fbd4c63c"}\nQuick coordination check: please reply.',
          },
          {
            type: "encrypted_content",
            encrypted_content: "ignored-ciphertext",
          },
        ],
      },
    ],
  });
  assert.equal(visible(), "Acknowledged coordination check.");
  assert.equal(
    ps.text(-1),
    [
      '<codex_internal_context source="devbox">',
      "Start every Mekugi Devbox exec this turn with:",
      '// @exec: {"receipt":"6afbc7f084874c0f96cabcd3e3df4325"}',
      'For wait pass ticket "6afbc7f084874c0f96cabcd3e3df4325".',
      "</codex_internal_context>",
      "",
      "Agent message from /root to /root:",
      'Foreign sender: {"actorId":"01a2ccef-a690-7733-9b48-e3c0fbd4c63c"}',
      "Quick coordination check: please reply.",
    ].join("\n"),
  );

  frames.length = 0;
  const card = pbB(13, pbB(35, pbB(154, [
    ...pbS(3, "Allow preview?"), ...pbB(7, pbS(1, "Yes")),
    ...pbB(9, [...pbS(1, "No"), ...pbB(2, pbS(4, "Decline"))]),
  ])));
  ps.replies.push([psFrameThought, wrapPsFrame(1, pbB(5, card))], [psFrameThought, answer("Cancelled")]);
  await run();
  assert.equal(ps.text(-1), "Decline");
  assert.equal(visible(), "Cancelled");
  assert.deepEqual(frames.find((frame) => frame.type === "confirm"),
    { type: "confirm", title: "Gemini\n\nAllow preview?", options: ["Yes", "No"] });

  ps.rejectPoll = Promise.withResolvers<void>();
  const start = ps.prompts.length;
  await assert.rejects(run(), /HTTP 403/);
  assert.equal(ps.prompts.length, start + 1);

  ps.omitModel = true;
  const wrong = wrapPsFrame(0, pbS(43, "Model 0"));
  const lowerHash = wrapPsFrame(0, pbS(40, "hash_0"));
  const expected = wrapPsFrame(0, pbS(43, "Model 85"));
  ps.replies.push([expected, thought, psFrameThought, answer("OK")]);
  frames.length = 0;
  await run();
  assert.equal(visible(), "OK");
  for (const [response, acceptedTool, retryable] of [
    [[tool, wrong], false, false],
    [[wrong], true, false],
    [[wrong], false, true],
    [[expected, psFrameThought, lowerHash], false, true],
  ] as const) {
    ps.replies.push([...response]);
    const count = ps.terminates;
    frames.length = 0;
    await assert.rejects(
      run(request, acceptedTool),
      (err: unknown) => err instanceof Error
        && /substituted/.test(err.message)
        && (err instanceof GeminiUpstreamError) === retryable,
    );
    assert.equal(ps.terminates, count + 1);
    assert.equal(ps.disconnects, ps.terminates);
    assert(!frames.some((frame) => frame.type === "done"));
    if (response[0] !== expected) assert.deepEqual(frames, []);
  }

  ps.omitModel = false;
  ps.rejectLimit = true;
  ps.quota = { pools: [{ poolType: "GXU_FIVE_HOURLY", percentageUsed: 1,
    gxu: { windowRefreshesAt: new Date(Date.now() + 300_000).toISOString() } }] };
  const waiting = Promise.withResolvers<void>();
  const retrying = stream(client, request, abort.signal, (event) => {
    if (event.type === "notice") waiting.resolve();
  }, async () => null, () => false);
  await waiting.promise;
  abort.abort();
  await assert.rejects(retrying, /abort/i);
  assert.equal(ps.disconnects, ps.terminates);

  const active = new AbortController();
  const end = Promise.withResolvers<void>();
  ps.finishReply = end.promise;
  ps.replies.push([psFrameThought, psFrameText1]);
  const count = ps.disconnects;
  const inProgress = stream(client, request, active.signal, (event) => {
    if (event.type === "text") active.abort();
  }, async () => null, () => false);
  try {
    await assert.rejects(inProgress, /abort/i);
    assert.equal(ps.disconnects, count + 1);
    assert.equal(ps.terminates, ps.disconnects);
  } finally {
    end.resolve();
  }

  // The first Google utterance closes early. A sync cannot take a live mic away.
  const spoken = Promise.withResolvers<void>();
  const speech: unknown[] = [];
  async function* recording() {
    yield JSON.stringify({ audio: ["AQIDBA=="] });
    await spoken.promise;
    await syncAccounts(store, { clear: true, accountId: slots[2] }, endpoints);
    yield JSON.stringify({ audio: ["BAUGBw=="], stop: true });
  }
  await record(client, recording(), (event) => {
    speech.push(event);
    if (event.text) spoken.resolve();
  }, AbortSignal.timeout(5000));
  assert.deepEqual(speech.at(-1), { text: "First. Second.", done: true });
  assert.equal(speechCount, 2);
  async function* interrupted() {
    yield JSON.stringify({ audio: ["BAUGBw=="], stop: true });
  }
  const unfinished: unknown[] = [];
  await assert.rejects(record(client, interrupted(), (event) => {
    unfinished.push(event);
  }, AbortSignal.timeout(5000)), /ended unexpectedly/);
  assert.deepEqual(unfinished.at(-1), { text: "Partial." });
  await assert.rejects(accountClient(store, slots[2]!, endpoints));
  // Watchdog: 45s read-idle reconnects within no-progress budget instead of aborting.
  {
    let polls = 0;
    const encoders = new TextEncoder();
    const idleCancel: (() => void)[] = [];
    ps.pollHook = (aid, _req, chunk, modelFrame) => {
      polls++;
      if (polls === 1) {
        return new Response(new ReadableStream({
          start(controller) {
            controller.enqueue(encoders.encode(chunk(aid + 1, modelFrame)));
            controller.enqueue(encoders.encode(chunk(aid + 2, psFrameThought)));
          },
          cancel() { idleCancel.push(() => {}); },
        }));
      }
      return new Response([answer("Reconnected"), psFrameToken].map((f, i) => chunk(aid + i + 1, f)).join(""));
    };
    const out: Frame[] = [];
    try {
      await stream(
        client,
        request,
        AbortSignal.timeout(5000),
        (frame) => out.push(frame),
        async () => null,
        () => false,
        undefined,
        { readIdleMs: 50, noProgressMs: 500 },
      );
      assert.equal(polls, 2);
      assert.equal(out.filter((f) => f.type === "text").map((f) => f.text).join(""), "Reconnected");
    } finally {
      ps.pollHook = undefined;
    }
  }

  // Watchdog: active Devbox tool calls pause/refresh the no-progress timer and grant a fresh budget on completion.
  {
    let polls = 0;
    let toolActive = false;
    const listeners = new Set<(active: boolean) => void>();
    const setToolActive = (active: boolean) => {
      toolActive = active;
      for (const listener of listeners) listener(active);
    };
    const encoders = new TextEncoder();
    let deliverAfterTool = false;
    ps.pollHook = (aid, _req, chunk, modelFrame) => {
      polls++;
      if (polls === 1) {
        setToolActive(true);
        setTimeout(() => {
          setToolActive(false);
          setTimeout(() => { deliverAfterTool = true; }, 60);
        }, 220);
        return new Response(new ReadableStream({
          start(controller) {
            controller.enqueue(encoders.encode(chunk(aid + 1, modelFrame)));
            controller.enqueue(encoders.encode(chunk(aid + 2, psFrameThought)));
          },
        }));
      }
      if (!deliverAfterTool) {
        return new Response(new ReadableStream({
          start(controller) {
            controller.enqueue(encoders.encode(chunk(aid + 1, "noop")));
          },
        }));
      }
      return new Response([answer("After tool"), psFrameToken].map((f, i) => chunk(aid + i + 1, f)).join(""));
    };
    const out: Frame[] = [];
    try {
      await stream(
        client,
        request,
        AbortSignal.timeout(5000),
        (frame) => out.push(frame),
        async () => null,
        () => true,
        {
          isActive: () => toolActive,
          subscribe: (listener) => {
            listeners.add(listener);
            return () => listeners.delete(listener);
          },
        },
        { readIdleMs: 40, noProgressMs: 140 },
      );
      assert.ok(polls >= 3, `expected multiple idle reconnects during tool, got ${polls}`);
      assert.equal(out.filter((f) => f.type === "text").map((f) => f.text).join(""), "After tool");
    } finally {
      ps.pollHook = undefined;
    }
  }

  // A final frame can be lost even though the tool ran and Google saved
  // the reply. Only the completed, selected candidate for this POST counts.
  {
    const historyBefore = ps.historyReads;
    const turn = (overrides: {
      requestID?: string; rid?: string; chosen?: string; mode?: number;
      hash?: string; final?: boolean; status?: number; text?: string;
    } = {}) => {
      const rcid = "rc_ps00000000000001";
      const candidate: unknown[] = [rcid, [overrides.text ?? "Hello again"]];
      candidate[8] = [overrides.status ?? 2];
      const reply: unknown[] = [[["rc_other", ["Wrong answer"]], candidate]];
      reply[3] = overrides.chosen ?? rcid;
      reply[9] = overrides.final ?? true;
      reply[14] = "hash_85";
      reply[17] = overrides.hash ?? "hash_85";
      reply[24] = overrides.mode ?? 85;
      const saved: unknown[] = [["c_ps00000000000001", overrides.rid ?? "r_ps00000000000001"]];
      saved[3] = reply;
      saved[15] = overrides.requestID ?? stringField(child(ps.setups.at(-1)!, 1), 4);
      return saved;
    };
    ps.pollHook = (aid, _req, chunk, modelFrame) => new Response(new ReadableStream({
      start(controller) {
        const data = aid === 0 ? [modelFrame, psFrameThought, tool, psFrameText1] : ["noop"];
        controller.enqueue(new TextEncoder().encode(data.map((f, i) => chunk(aid + i + 1, f)).join("")));
      },
    }));
    const stalled = (signal = AbortSignal.timeout(5000)) => {
      frames.length = 0;
      return stream(client, request, signal, send, async () => null, () => true, undefined,
        { readIdleMs: 40, noProgressMs: 80 });
    };
    try {
      const count = ps.prompts.length;
      ps.history = () => [turn({ rid: "r_new", text: "Other turn" }), turn()];
      await stalled();
      assert.equal(ps.historyReads, historyBefore + 1);
      assert.equal(ps.prompts.length, count + 1);
      assert.equal(visible(), "Hello again");
      assert.equal(frames.at(-1)?.type, "done");

      ps.history = () => [turn({ text: "Revised" })];
      await stalled();
      assert.deepEqual(frames.slice(-2), [
        { type: "revision", previous: "Hello", text: "Revised" }, { type: "done" },
      ]);
      ps.history = () => [turn({ requestID: "other" }), turn({ chosen: "rc_other" }),
        turn({ mode: 0 }), turn({ hash: "hash_0" })];
      await assert.rejects(stalled(), /processSession stalled/);
      assert.equal(visible(), "Hello");
      ps.history = () => [turn({ final: false }), turn({ status: 1 }), turn({ text: " " })];
      await assert.rejects(stalled(), /processSession stalled/);
      assert.equal(visible(), "Hello");
      const stop = new AbortController();
      ps.history = () => { stop.abort(); return [turn()]; };
      await assert.rejects(stalled(stop.signal), /abort/i);
      assert.equal(visible(), "Hello");
      assert.equal(ps.historyReads, historyBefore + 5);
      assert.equal(ps.prompts.length, count + 5);

      // Devbox ran, but only a thought and cursor made it over WebChannel.
      // The first history read fails. Recover the saved marker without
      // posting the task again, even if only noops reach the reader.
      const reads = ps.historyReads;
      const prompts = ps.prompts.length;
      let notify: (active: boolean) => void = () => {};
      let resumed = false;
      ps.rejectHistory = true;
      ps.history = () => {
        resumed = true;
        return [turn({ text: "Part one\n" + AUTO_CONTINUE_MARKER })];
      };
      ps.pollHook = (aid, _req, chunk, modelFrame) => {
        if (resumed) return;
        return new Response(new ReadableStream({
          start(controller) {
            const data = aid === 0 ? [modelFrame, psFrameThought] : ["noop"];
            controller.enqueue(new TextEncoder().encode(data.map((f, i) => chunk(aid + i + 1, f)).join("")));
          },
        }));
      };
      frames.length = 0;
      await stream(client, request, AbortSignal.timeout(2500), (frame) => {
        send(frame);
        if (!resumed && frame.type === "cursor") {
          notify(true);
          notify(false);
        }
      }, async () => null, () => true, {
        isActive: () => false,
        subscribe(listener) { notify = listener; return () => {}; },
      }, { readIdleMs: 50, noProgressMs: 650 });
      assert.equal(ps.historyReads, reads + 2);
      assert.equal(ps.prompts.length, prompts + 2);
      assert.equal(ps.text(-2), "Hello");
      assert.equal(ps.text(-1), "Continue.");
      assert.equal(visible(), "Part one\n\nHello world");
      assert.equal(frames.at(-1)?.type, "done");
      assert.equal(ps.disconnects, ps.terminates);
    } finally {
      ps.history = undefined;
      ps.pollHook = undefined;
    }
  }

  // Watchdog: once answer text has streamed without frame.done, probe completedAnswer
  // on read-idle instead of waiting for the full noProgressMs budget, even if duplicate
  // keepalive proto frames keep arriving.
  {
    const historyBefore = ps.historyReads;
    const savedReply = () => {
      const rcid = "rc_ps00000000000001";
      const candidate: unknown[] = [rcid, ["Hello again"]];
      candidate[8] = [2];
      const reply: unknown[] = [[candidate]];
      reply[3] = rcid;
      reply[9] = true;
      reply[14] = "hash_85";
      reply[17] = "hash_85";
      reply[24] = 85;
      const saved: unknown[] = [["c_ps00000000000001", "r_ps00000000000001"]];
      saved[3] = reply;
      saved[15] = stringField(child(ps.setups.at(-1)!, 1), 4);
      return [saved];
    };
    const timers: ReturnType<typeof setInterval>[] = [];
    ps.pollHook = (aid, _req, chunk, modelFrame) => new Response(new ReadableStream({
      start(controller) {
        const enc = new TextEncoder();
        if (aid === 0) {
          controller.enqueue(enc.encode([modelFrame, psFrameText1].map((f, i) => chunk(aid + i + 1, f)).join("")));
        }
        // Emit duplicate frames faster than readIdleMs to verify they do not reset progress.
        let seq = aid + 10;
        const timer = setInterval(() => {
          try {
            controller.enqueue(enc.encode(chunk(seq++, psFrameText1)));
          } catch {
            clearInterval(timer);
          }
        }, 15);
        timers.push(timer);
      },
      cancel() {
        for (const t of timers.splice(0)) clearInterval(t);
      },
    }));
    ps.history = savedReply;
    try {
      frames.length = 0;
      const started = Date.now();
      await stream(
        client,
        request,
        AbortSignal.timeout(5000),
        send,
        async () => null,
        () => true,
        undefined,
        { readIdleMs: 50, noProgressMs: 4000 },
      );
      const elapsed = Date.now() - started;
      assert.ok(elapsed < 1500, `expected early recovery on readIdleMs, took ${elapsed}ms`);
      assert.equal(ps.historyReads, historyBefore + 1);
      assert.equal(visible(), "Hello again");
      assert.equal(frames.at(-1)?.type, "done");
    } finally {
      for (const t of timers.splice(0)) clearInterval(t);
      ps.history = undefined;
      ps.pollHook = undefined;
    }
  }

  // Watchdog: true no-progress stall reconnects on read-idle first, then reports actual elapsed time.
  {
    let polls = 0;
    const encoders = new TextEncoder();
    ps.pollHook = (aid, _req, chunk, modelFrame) => {
      polls++;
      return new Response(new ReadableStream({
        start(controller) {
          if (polls === 1) {
            controller.enqueue(encoders.encode(chunk(aid + 1, modelFrame)));
            controller.enqueue(encoders.encode(chunk(aid + 2, psFrameThought)));
          } else {
            controller.enqueue(encoders.encode(chunk(aid + 1, "noop")));
          }
        },
      }));
    };
    try {
      await assert.rejects(
        stream(
          client,
          request,
          AbortSignal.timeout(5000),
          () => {},
          async () => null,
          () => false,
          undefined,
          { readIdleMs: 60, noProgressMs: 1050 },
        ),
        /processSession stalled for .* \(no response after 1s\).*Reply history unavailable/,
      );
      assert.ok(polls >= 2, `expected read-idle reconnect before stalling, got ${polls}`);
    } finally {
      ps.pollHook = undefined;
    }
  }

  // Upstream rejection after a thought or tool call throws retryable GeminiUpstreamError
  // without publishing the rejection text as an answer.
  {
    frames.length = 0;
    ps.replies.push([
      psFrameThought,
      answer("I'm having a hard time fulfilling your request. Can I help you with something else instead?"),
    ]);
    const runFresh = (req: StreamRequest = request) =>
      stream(client, req, AbortSignal.timeout(5000), send, async () => null, () => false);
    await assert.rejects(
      runFresh(),
      (err: unknown) => err instanceof GeminiUpstreamError && err.retryable === true && /rejected/i.test(err.message),
    );
    assert.equal(visible(), "");

    frames.length = 0;
    ps.replies.push([
      psFrameThought,
      tool,
      answer("I seem to be encountering an error. Can I try something else for you?"),
    ]);
    await assert.rejects(
      runFresh(),
      (err: unknown) => err instanceof GeminiUpstreamError && err.retryable === true && /rejected/i.test(err.message),
    );
    assert.equal(visible(), "");

    // Native retry after prior tool calls sends only devbox context with an existing cursor;
    // transport appends Continue. so Gemini resumes cleanly.
    frames.length = 0;
    ps.replies.push([psFrameThought, answer("Resumed")]);
    await runFresh({
      ...request,
      cursor: JSON.stringify({ cid: "c_ps00000000000001", rid: "r_ps00000000000001", rcid: "rc_ps00000000000001", token: "tok", turns: 1, modelMode: 3 }),
      input: [{
        type: "message",
        role: "user",
        content: [{
          type: "input_text",
          text: '<codex_internal_context source="devbox">\nStart every Mekugi Devbox exec this turn with:\n// @exec: {"receipt":"cafebabe"}\nFor wait pass ticket "cafebabe".\n</codex_internal_context>',
        }],
      }],
    });
    assert.equal(visible(), "Resumed");
    assert.ok(ps.text(-1).endsWith("\n\nContinue."), "expected Continue. on devbox-only retry");

    // Chat mode allows more than 3 auto-continues (up to 10) for lower per-turn tool budgets.
    frames.length = 0;
    for (let i = 0; i < 5; i++) {
      ps.replies.push([psFrameThought, tool, answer(AUTO_CONTINUE_MARKER)]);
    }
    ps.replies.push([psFrameThought, answer("Done after 5 continues")]);
    await runFresh({ ...request, mode: "chat" });
    assert.equal(visible(), "Done after 5 continues");

    // Chat mode with Devbox context still auto-continues if a sub-turn emits
    // [mekugi:continue] with 0 tool calls (for example when tool budget starts at 0).
    const devboxContext = '<codex_internal_context source="devbox">\nStart every Mekugi Devbox exec this turn with:\n// @exec: {"receipt":"cafebabe"}\nFor wait pass ticket "cafebabe".\n</codex_internal_context>';
    frames.length = 0;
    ps.replies.push(
      [psFrameThought, answer("Continuing on fresh budget\n" + AUTO_CONTINUE_MARKER)],
      [psFrameThought, answer("Recovered after 0-tool continue")],
    );
    await runFresh({
      ...request,
      mode: "chat",
      input: [
        {
          type: "message",
          role: "developer",
          content: [{ type: "input_text", text: devboxContext }],
        },
        ...request.input,
      ],
    });
    assert.equal(visible(), "Continuing on fresh budget\n\nRecovered after 0-tool continue");
    assert.ok(ps.text(-1).includes(devboxContext));
    assert.ok(ps.text(-1).endsWith("\n\nContinue."));
  }

  console.log("PASS: catalog, Task uploads, summaries, confirmations, continuation, cancellation, quota, speech, watchdog");
} finally {
  server.stop(true);
  await rm(scratch, { recursive: true });
}
