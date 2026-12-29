import { setSystemTime } from "bun:test";
import assert from "node:assert/strict";
import { mkdir, mkdtemp, readdir, realpath, rm, stat, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { GeminiAcpAdapter, selectBestGeminiAccount } from "./acp-adapter";
import {
  decodeProcessSessionFrame,
  encodeProcessSessionDisconnect,
  parseProtoFields,
  prependWorkspaceContext,
  visibleGeminiPrompt,
} from "./gemini-web";
import { resolveDevboxMcp } from "./devbox-mcp";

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

const png = { type: "image", data: "AQID", mimeType: "image/png" };
const note = {
  type: "resource",
  resource: { uri: "attachment://upload/note.txt", text: "hello", mimeType: "text/plain" },
  _meta: { "mekugi.dev/attachment": { name: "note.txt" } },
};
const clip = {
  type: "resource",
  resource: { uri: "attachment://upload/clip.mov", blob: "AP8B", mimeType: "video/quicktime" },
  _meta: { "mekugi.dev/attachment": { name: "clip.mov" } },
};
const audio = {
  type: "audio", data: "AQID", mimeType: "audio/x-wav",
  _meta: { "mekugi.dev/attachment": { name: "voice.wav" } },
};
const jpeg = { type: "image", data: "BAU=", mimeType: "image/jpeg" };

class TaskChannel {
  readonly headers: Fields[] = [];
  readonly setups: Fields[] = [];
  readonly prompts: Fields[] = [];
  readonly uploads: unknown[] = [];
  readonly replies: string[][] = [];
  cancels = 0;
  disconnects = 0;
  terminates = 0;
  beforeReply?: Promise<void>;
  finishReply?: Promise<void>;
  onPrompt?: (text: string) => void;
  rejectOpen = false;
  omitModel = false;
  quota?: { pools: unknown[] };
  rejectLimit = false;
  rejectPoll?: ReturnType<typeof Promise.withResolvers<void>>;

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
        this.onPrompt?.(this.text(-1));
        this.rejectPoll?.resolve();
      }
      if (fields.has(4)) this.disconnects++;
      if (fields.has(5)) this.cancels++;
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
    // Neon can send only heartbeats for over 90s before its first answer.
    if (!this.replies.length && aid < 3) {
      setSystemTime(Date.now() + 32_000);
      return new Response(chunk(aid + 1, "noop"));
    }
    await this.beforeReply;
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

const tempRoot = await mkdtemp(join(await realpath(tmpdir()), "mekugi-gemini-acp-test-"));
const cookieFile = join(tempRoot, "cookies.json");
const journal = join(tempRoot, "devbox-exec-history.jsonl");
const startedMs = Date.parse("2026-01-01T00:00:00.000Z");
const commands = ["git status", "rg -n TODO src"];
const records = commands.map((cmd, i) => ({
  startedMs,
  finishedMs: startedMs + (i + 1) * 10,
  code: [
    'const sbx = Object.freeze({ list: () => tools.sbx_call({ op: "list" }) });',
    `text(await tools.exec_command({cmd: "${cmd}"}))`,
  ].join("\n"),
  output: i === 0 ? "Wall time: 0.0100 seconds\nScript running with cell ID local-1" : "output " + i,
  items: [{ type: "commandExecution", id: "cm-cmd-" + i, command: cmd, status: "completed" }],
}));
let liveWait = false;
let wakeupTime = 0;
let waitMetadataPending = true;
let onToolUpdate: ((tool: string, status: string) => void) | undefined;
let lateReceipt = false;
let useCompletionTimes = false;
let cancelOnReceipt: (() => void) | undefined;
const emitted: Record<string, unknown>[] = [];
const renames: { slot: number; payload: unknown }[] = [];
let hasDevboxMcp = false;
const channel = new TaskChannel();
const permission = Promise.withResolvers<void>();
const speechPosts: URLSearchParams[] = [];
const speechSlots: string[] = [];
const speechFrame = (seq: number, bytes: number[]) => {
  const batch = JSON.stringify([[seq, [Buffer.from(bytes).toString("base64")]]]);
  return batch.length + "\n" + batch;
};

const server = Bun.serve({
  port: 0,
  async fetch(req) {
    const url = new URL(req.url);
    if (url.pathname === "/speech") {
      assert.equal(req.headers.get("x-goog-api-key"), "speechKey");
      if (url.searchParams.has("CVER")) {
        speechSlots.push(req.headers.get("x-goog-authuser")!);
        return new Response('[[0,["c","speech-id"]]]', { headers: { "x-http-session-id": "gsid" } });
      }
      if (req.method === "GET") {
        const partial = pbB(1253625, pbB(1, pbB(4, pbB(14, pbS(1, "hello")))));
        const final = pbB(1253625, pbB(1, pbB(3, pbB(3, pbS(1, "Hello.")))));
        return new Response(speechFrame(1, partial) + speechFrame(2, final) + speechFrame(3, pbV(1, 1)));
      }
      if (!url.searchParams.has("TYPE")) speechPosts.push(new URLSearchParams(await req.text()));
      return new Response("");
    }
    const authMatch = url.pathname.match(/^\/(?:u\/(\d+)\/)?(app|_\/BardChatUi\/data\/batchexecute)$/);
    const authUserIdx = authMatch?.[1] ? Number(authMatch[1]) : 0;
    if (authMatch?.[2] === "app") {
      const emailBySlot: Record<number, string> = {
        0: "dev@example.com",
        1: "nomcp@example.com",
        2: "high@example.com",
        3: "free@example.com",
      };
      // Google redirects out-of-range /u/3 back to slot 0 email.
      const email = emailBySlot[authUserIdx] ?? "dev@example.com";
      return new Response(makeBootstrapHtml(email), { headers: { "content-type": "text/html" } });
    }
    if (authMatch?.[2] === "_/BardChatUi/data/batchexecute") {
      const rpcids = url.searchParams.get("rpcids") ?? "";
      if (rpcids === "otAQ7b") {
        // Model catalog: mode 1 (Flash), mode 2 (Pro)
        const row1: unknown[] = Array.from({ length: 18 }, () => null);
        row1[0] = "hash_flash";
        row1[11] = "Flash";
        row1[17] = 1;
        const row2: unknown[] = Array.from({ length: 18 }, () => null);
        row2[0] = "hash_pro";
        row2[11] = "Pro";
        row2[17] = 2;
        const payload: unknown[] = Array.from({ length: 18 }, () => null);
        payload[0] = 1;
        payload[15] = [row1, row2];
        if (authUserIdx === 3) {
          payload[15] = [row1];
          payload[16] = [];
          payload[17] = [];
        } else {
          payload[16] = [8];
          payload[17] = [19];
        }
        return new Response(batchRpcBody("otAQ7b", payload));
      }
      if (rpcids === "SFvMZb") {
        const slotHasDevbox = hasDevboxMcp && authUserIdx !== 1;
        const rows = slotHasDevbox
          ? [["devbox-1", null, "Mekugi Devbox", "Remote V8 devbox", null, null, [1]]]
          : [["other-1", null, "Other Connector", "Not devbox", null, null, [1]]];
        return new Response(batchRpcBody("SFvMZb", [rows]));
      }
      if (rpcids === "MUAZcd") {
        const form = new URLSearchParams(await req.text());
        const payload = JSON.parse(JSON.parse(form.get("f.req")!)[0][0][1]);
        renames.push({ slot: authUserIdx, payload });
        return new Response(batchRpcBody(rpcids, [null, payload[2][1] === "Rejected" ? null : payload[2]]));
      }
      if (rpcids === "MaZiqc") {
        return new Response(batchRpcBody(rpcids, [[["c_ps00000000000001", "Check"]]]));
      }
      if (rpcids === "hNvQHb") {
        const body = await req.text();
        if (body.includes("c_ps00000000000001") || body.includes("c_other")) {
          const cid = body.includes("c_ps00000000000001") ? "c_ps00000000000001" : "c_other";
          const reply = Array(5).fill(null);
          // The terminal live frame outran the write. Gemini identifies
          // the first call as list_boxes only in its saved turn.
          if (lateReceipt) await writeFile(journal, JSON.stringify(records[1]));
          // The current request can be visible before its first step.
          if (liveWait && waitMetadataPending) {
            waitMetadataPending = false;
            return new Response(batchRpcBody("hNvQHb", [[[[cid, "r_ps00000000000001"], null, [["Check"]], reply]]]));
          }
          if (wakeupTime) {
            const step = Array(18).fill(null);
            const entry = Array(10).fill(null);
            entry[4] = "Mekugi Devbox";
            entry[7] = [["custom_mcp__devbox-1", "schedule_wakeup"]];
            step[12] = [[entry]];
            step[17] = wakeupTime * 1000;
            reply[4] = [step];
            return new Response(batchRpcBody("hNvQHb", [[[[cid, "r_ps00000000000001"], null, [[channel.text(-1)]], reply]]]));
          }
          reply[4] = records.map((record, index) => {
            const step = Array(18).fill(null);
            const entry = Array(10).fill(null);
            entry[4] = "Mekugi Devbox";
            entry[7] = [["custom_mcp__devbox-1", liveWait && !index ? "wait" : lateReceipt && !index ? "list_boxes" : "exec"]];
            entry[9] = cid + "-step-" + index;
            step[12] = [[entry]];
            step[17] = (useCompletionTimes ? record.finishedMs : record.startedMs) * 1000;
            return step;
          });
          return new Response(batchRpcBody("hNvQHb", [[[[cid, "r_ps00000000000001"], null, [["Check"]], reply]]]));
        }
        if (body.includes("c_missing_code5")) {
          const envelope = JSON.stringify([["wrb.fr", "hNvQHb", null, null, null, [5]]]);
          return new Response(`)]}'\n\n${envelope}\n`);
        }
      }
      return new Response(batchRpcBody(rpcids, [[]]));
    }
    if (url.pathname === "/RotateCookiesPage" || url.pathname === "/RotateCookies") {
      return new Response("{}", { headers: { "content-type": "application/json" } });
    }
    return channel.handle(req);
  },
});

try {
  const origin = `http://127.0.0.1:${server.port}`;
  const makeJournalAdapter = () => new GeminiAcpAdapter({
    instructionHome: tempRoot,
    devboxJournalPath: journal,
    cookieFile,
    endpoints: {
      geminiOrigin: origin,
      speechUrl: origin + "/speech",
      processSessionUrl: `${origin}/v1/processSession`,
      uploadUrl: `${origin}/upload`,
      rotatePageUrl: `${origin}/RotateCookiesPage`,
      rotateCookiesUrl: `${origin}/RotateCookies`,
    },
    emit: (msg) => {
      emitted.push(msg);
      if (msg.method === "session/request_permission") permission.resolve();
      const update = msg.params?.update as { rawInput?: { ToolName: string }; status: string };
      if (update?.rawInput) onToolUpdate?.(update.rawInput.ToolName, update.status);
      if (msg.method === "session/update" && (msg.params?.update as { rawOutput?: unknown })?.rawOutput) {
        cancelOnReceipt?.();
      }
    },
  });

  const adapter = makeJournalAdapter();
  // 2. initialize
  await adapter.handleMessage({ jsonrpc: "2.0", id: 1, method: "initialize" });
  const initResp = emitted.pop() as { result: { agentInfo: { name: string } } };
  assert.equal(initResp.result.agentInfo.name, "gemini");

  // 3. authenticate fails closed when Mekugi Devbox MCP is missing
  await adapter.handleMessage({
    jsonrpc: "2.0",
    id: 2,
    method: "authenticate",
    params: {
      methodId: "gemini-cookies",
      cookies: "SAPISID=abc123; __Secure-1PSID=psid_1",
    },
  });
  const failAuth = emitted.pop() as { error?: { message: string } };
  assert.match(failAuth.error?.message ?? "", /Mekugi Devbox/);

  // 4. authenticate succeeds once Mekugi Devbox MCP is enabled
  hasDevboxMcp = true;
  await adapter.handleMessage({ jsonrpc: "2.0", id: 3, method: "authenticate" });
  const okAuth = emitted.pop() as { result: { authenticated: boolean; devboxMcp: { id: string } } };
  assert.equal(okAuth.result.authenticated, true);
  assert.equal(okAuth.result.devboxMcp.id, "custom_mcp__devbox-1");

  // 5. session/new + session/set_config_option
  await adapter.handleMessage({ jsonrpc: "2.0", id: 4, method: "session/new" });
  const newResp = emitted.pop() as { result: { sessionId: string } };
  const sid = newResp.result.sessionId;
  await adapter.handleMessage({
    jsonrpc: "2.0",
    id: 5,
    method: "session/set_config_option",
    params: { sessionId: sid, configId: "model", value: "2" },
  });
  emitted.pop();

  // 6. session/prompt auto-injects Mekugi Devbox without manual @mention or prompt harness
  const toolStatus = (status: number) => wrapPsFrame(0, pbB(7, pbB(2, [
    ...pbS(1, "custom_mcp__devbox-1"),
    ...pbB(2, pbS(3, "Mekugi Devbox")),
    ...pbV(3, status),
  ])));
  setSystemTime(startedMs + 200);
  // Use the actual prompt's marker, just as a Devbox client would. An
  // unmarked record and another chat both have equally close timestamps.
  const prompt = Promise.withResolvers<string>();
  channel.onPrompt = prompt.resolve;
  channel.beforeReply = prompt.promise.then(async (text) => {
    const marker = text.split("\n").find((line) => line.startsWith("// mekugi-chat:"));
    assert.ok(marker);
    const unmarked = { ...records[0], code: "legacy()" };
    const other = { ...records[0], code: "// mekugi-chat:other\nother()" };
    for (const record of records) record.code = record.code.replace("\n", "\n" + marker + "\n");
    await writeFile(journal, [unmarked, other, ...records].map((v) => JSON.stringify(v)).join("\n"));
  });
  const resultText = "Done.\n\n[Figure: Status](mekugi:figure/fig_1234567890abcdef)";
  const videoMarker = "http://googleusercontent.com/generated_video_content/123";
  const videoRef = "![Generated video](gemini-video/123.mp4)";
  channel.replies.push([
    toolStatus(1),
    toolStatus(4),
    // The final exec has no terminal frame before the answer.
    toolStatus(1),
    wrapPsFrame(0, pbB(5, [
      ...pbB(2, pbS(1, resultText + "\n\nhttp://googleusercontent.com/lmdx_content/abc123\n\n" + videoMarker)),
      ...pbB(37, pbB(1, pbS(1, "Inspecting repository status... Done."))),
    ])),
    wrapPsFrame(1, pbB(5, pbB(2, pbS(1, resultText + "\n\n" + videoMarker)))),
  ]);
  emitted.length = 0;
  await adapter.handleMessage({
    jsonrpc: "2.0",
    id: 6,
    method: "session/prompt",
    params: { sessionId: sid, prompt: [{ type: "text", text: "Check git status" }] },
  });
  const promptResp = emitted.at(-1) as { result: { stopReason: string } };
  assert.equal(promptResp.result.stopReason, "end_turn");

  assert.equal(
    channel.text(0).split("\n\n<mekugi-session-context>")[0],
    "[Use Mekugi Devbox for shell, files, and figures]\n\nCheck git status",
  );
  assert.equal(channel.checkTurn(0, 2).has(72), false);
  assert.equal(stringField(child(channel.setups[0]!, 1), 2), "hash_pro");

  const updates = emitted.filter((m) => m.method === "session/update") as {
    params: {
      update: {
        sessionUpdate: string;
        content?: { text: string };
        toolCallId?: string;
        status?: string;
        rawInput?: { ServerName?: string; ToolName?: string; Arguments?: { code?: string } };
        rawOutput?: { text?: string };
        mekugiItems?: unknown[];
        devboxCell?: { cellId: string; startedMs: number };
      };
    };
  }[];
  assert.ok(
    updates.some(
      (u) =>
        u.params.update.sessionUpdate === "agent_thought_chunk" &&
        u.params.update.content?.text.includes("Inspecting repository status"),
    ),
  );
  assert.ok(
    updates.some(
      (u) =>
        u.params.update.sessionUpdate === "tool_call" &&
        u.params.update.status === "in_progress" &&
        u.params.update.rawInput?.ServerName === "Mekugi Devbox" &&
        u.params.update.rawInput?.ToolName === "tool",
    ),
  );
  assert.ok(
    updates.some(
      (u) =>
        u.params.update.sessionUpdate === "tool_call_update" &&
        u.params.update.status === "completed",
    ),
  );
  const msgChunks = updates
    .filter((u) => u.params.update.sessionUpdate === "agent_message_chunk")
    .map((u) => u.params.update.content?.text ?? "")
    .join("");
  assert.equal(msgChunks, resultText + "\n\n" + videoRef);

  setSystemTime();
  const projected = (events: typeof updates) => {
    const byId = new Map<string, { code?: unknown; output?: unknown; items?: unknown; completed: boolean }>();
    for (const { params } of events) {
      const update = params.update;
      if (update.sessionUpdate !== "tool_call_update" || !update.toolCallId) continue;
      const cur = byId.get(update.toolCallId) ?? { completed: false };
      if (update.status === "completed") cur.completed = true;
      if (update.rawInput?.Arguments?.code !== undefined) cur.code = update.rawInput.Arguments.code;
      if (update.rawOutput?.text !== undefined) cur.output = update.rawOutput.text;
      if (update.mekugiItems !== undefined) cur.items = update.mekugiItems;
      byId.set(update.toolCallId, cur);
    }
    return [...byId.values()]
      .filter((c) => c.completed)
      .map((c) => [c.code, c.output, c.items]);
  };
  const expected = records.map((record) => [record.code, record.output, record.items]);
  assert.deepEqual(projected(updates), expected);
  const cells = (events: typeof updates) => events.flatMap(({ params }) => params.update.devboxCell ?? []);
  assert.deepEqual(cells(updates), [{ cellId: "local-1", startedMs }]);
  // Rotate before even the first reload: only live capture can save these.
  await writeFile(journal, "");
  const receiptDir = join(tempRoot, "devbox-receipts");
  const [file] = await readdir(receiptDir);
  assert.equal((await stat(join(receiptDir, file!))).mode & 0o777, 0o600);
  for (const sessionId of ["c_other", sid, "c_other"]) {
    emitted.length = 0;
    await adapter.handleMessage({
      jsonrpc: "2.0", id: 61, method: "session/load", params: { sessionId },
    });
    assert.equal(emitted.pop()?.error, undefined, sessionId);
    const replay = emitted.filter((m) => m.method === "session/update") as typeof updates;
    assert.deepEqual(projected(replay), sessionId === sid ? expected : [[undefined, undefined, undefined], [undefined, undefined, undefined]]);
    assert.deepEqual(cells(replay), sessionId === sid ? cells(updates) : []);
  }

  // No warm session or shared journal survives the connector restart.
  const cold = makeJournalAdapter();
  await cold.handleMessage({ jsonrpc: "2.0", id: 62, method: "authenticate" });
  for (const sessionId of [sid, "c_ps00000000000001", "c_other"]) {
    emitted.length = 0;
    await cold.handleMessage({ jsonrpc: "2.0", id: 63, method: "session/load", params: { sessionId } });
    assert.equal(emitted.pop()?.error, undefined);
    const replay = emitted.filter((m) => m.method === "session/update") as typeof updates;
    const other = sessionId === "c_other";
    assert.deepEqual(projected(replay), other ? [[undefined, undefined, undefined], [undefined, undefined, undefined]] : expected);
    assert.deepEqual(cells(replay), other ? [] : cells(updates));
  }

  // When Gemini timestamps steps at completion, the second start
  // can be closer to the first completion than the first start is.
  useCompletionTimes = true;
  const later = startedMs + 60_000;
  Object.assign(records[0]!, { startedMs: later, finishedMs: later + 10_000 });
  Object.assign(records[1]!, { startedMs: later + 10_001, finishedMs: later + 13_000 });
  await writeFile(journal, records.map((r) => JSON.stringify(r)).join("\n"));
  for (const id of [66, 67]) {
    emitted.length = 0;
    await cold.handleMessage({ jsonrpc: "2.0", id, method: "session/load", params: { sessionId: sid } });
    const replay = emitted.filter((m) => m.method === "session/update") as typeof updates;
    assert.deepEqual(projected(replay), expected);
    await writeFile(journal, "");
  }
  useCompletionTimes = false;
  lateReceipt = true;
  for (const buffered of [false, true]) {
    records[1]!.startedMs = Date.now();
    records[1]!.finishedMs = records[1]!.startedMs + 2;
    if (buffered) await writeFile(journal, JSON.stringify(records[1]));
    channel.replies.push([toolStatus(1), toolStatus(4), toolStatus(1), toolStatus(4), psFrameTextDone]);
    emitted.length = 0;
    await cold.handleMessage({
      jsonrpc: "2.0", id: 64, method: "session/prompt",
      params: { sessionId: sid, prompt: [{ type: "text", text: "List and check" }] },
    });
    assert.deepEqual(emitted.at(-1)?.result, { stopReason: "end_turn" });
    const settled = new Map<string, { toolName?: unknown; code?: unknown; items?: unknown }>();
    for (const { params } of emitted.filter((m) => m.method === "session/update") as typeof updates) {
      const u = params.update;
      if (u.sessionUpdate !== "tool_call_update" || !u.toolCallId) continue;
      const cur = settled.get(u.toolCallId) ?? {};
      if (u.rawInput) {
        cur.toolName = u.rawInput.ToolName;
        cur.code = u.rawInput.Arguments?.code;
      }
      if (u.mekugiItems !== undefined) cur.items = u.mekugiItems;
      settled.set(u.toolCallId, cur);
    }
    assert.deepEqual([...settled.values()].map((u) => [u.toolName, u.code, u.items]), [
      ["list_boxes", undefined, undefined], ["exec", records[1]!.code, records[1]!.items],
    ]);
  }
  lateReceipt = false;

  // Gemini saves only the method. The authenticated Devbox receipt, not
  // the time quoted by the assistant, drives both live and replay updates.
  emitted.length = 0;
  await cold.handleMessage({ jsonrpc: "2.0", id: 109, method: "session/new", params: {} });
  const wakeSid = (emitted.pop() as { result: { sessionId: string } }).result.sessionId;
  const message = { type: "agentMessage", delivery: "async", id: "notice", text: "Running checks" };
  const wakePrompt = Promise.withResolvers<string>();
  channel.onPrompt = wakePrompt.resolve;
  const at = new Date(Date.now() + 900_000).toISOString();
  channel.beforeReply = wakePrompt.promise.then(async text => {
    const ticket = text.match(/ticket="([a-f0-9]{24}):([a-f0-9]{32})"/);
    assert.ok(ticket);
    assert.match(text, /tools\.request_user_input_async/);
    assert.match(text, /tools\.send_message_to_user_async/);
    const messages = join(tempRoot, "devbox-messages");
    await mkdir(messages);
    await writeFile(join(messages, ticket[1] + ".jsonl"), [
      JSON.stringify({ turn: "old", items: [{ ...message, text: "wrong" }] }),
      JSON.stringify({ turn: ticket[2], items: [message] }),
      "{",
    ].join("\n"));
    wakeupTime = Date.now();
    const dir = join(tempRoot, "devbox-wakeups");
    await mkdir(dir);
    await writeFile(join(dir, ticket[1] + ".jsonl"), [
      JSON.stringify({ startedMs: wakeupTime - 1000, turn: "old", id: "w0", at, reason: "wrong" }),
      JSON.stringify({ startedMs: wakeupTime, turn: ticket[2], id: "w2", at, reason: "Check CI" }),
      "{",
    ].join("\n"));
  });
  channel.replies.push([toolStatus(1), toolStatus(4), psFrameTextDone]);
  for (const method of ["session/prompt", "session/load"]) {
    emitted.length = 0;
    await cold.handleMessage({
      id: 110, method,
      params: { sessionId: wakeSid, prompt: [{ type: "text", text: "Schedule a check" }] },
    });
    assert.equal(emitted.pop()?.error, undefined);
    const messages = (emitted.filter(m => m.method === "session/update") as typeof updates)
      .flatMap(m => m.params.update.mekugiItems ?? [])
      .filter((item: any) => item?.type === "agentMessage");
    assert.deepEqual(messages, [message]);
    const receipts = (emitted.filter(m => m.method === "session/update") as typeof updates)
      .map(m => m.params.update)
      .filter(u => u.rawInput?.ToolName === "schedule_wakeup" && u.rawOutput?.text);
    assert.equal(receipts.length, 1);
    assert.equal(receipts[0]?.status, "completed");
    assert.deepEqual(receipts[0]?.rawInput?.Arguments, { reason: "Check CI" });
    assert.deepEqual(JSON.parse(receipts[0]!.rawOutput!.text!), { id: "w2", at });
  }
  // A fresh request in the same chat cannot arm a past turn's timer.
  emitted.length = 0;
  channel.replies.push([toolStatus(1), toolStatus(4), psFrameTextDone]);
  await cold.handleMessage({
    id: 111, method: "session/prompt",
    params: { sessionId: sid, prompt: [{ type: "text", text: "Another check" }] },
  });
  assert.doesNotMatch(JSON.stringify(emitted), /Check CI|wrong|Running checks/);
  assert.match(JSON.stringify(emitted), /did not schedule/);
  emitted.length = 0;
  await cold.handleMessage({ id: 112, method: "session/load", params: { sessionId: sid } });
  assert.equal(emitted.pop()?.error, undefined);
  const missing = (emitted.filter(m => m.method === "session/update") as typeof updates)
    .map(m => m.params.update)
    .find(u => u.rawInput?.ToolName === "schedule_wakeup" && u.rawOutput);
  assert.equal(missing?.status, "failed");
  assert.match(missing?.rawOutput?.text ?? "", /did not schedule/);
  wakeupTime = 0;
  await cold.handleMessage({
    jsonrpc: "2.0", id: 64, method: "session/close", params: { sessionId: wakeSid },
  });
  await cold.handleMessage({
    jsonrpc: "2.0", id: 65, method: "session/close", params: { sessionId: sid },
  });
  assert.deepEqual(emitted.at(-1)?.result, {});
  assert.deepEqual(await readdir(receiptDir), []);
  assert.deepEqual(await readdir(join(tempRoot, "devbox-wakeups")), []);
  assert.deepEqual(await readdir(join(tempRoot, "devbox-messages")), []);
  // A second adapter already has the pre-turn file. Keep WebChannel
  // open, with no assistant text, while checking both IDs and tool names.
  const peer = makeJournalAdapter();
  await peer.handleMessage({ id: 90, method: "authenticate" });
  const listing = async (client: GeminiAcpAdapter) => {
    await client.handleMessage({ id: 91, method: "session/list" });
    const rows = emitted.findLast(m => m.id === 91)!.result as {
      sessions: { sessionId: string; _meta: { remoteCid?: string } }[];
    };
    return rows.sessions.map(s => [s.sessionId, s._meta.remoteCid]);
  };
  assert.deepEqual(await listing(peer), [["c_ps00000000000001", undefined]]);
  await cold.handleMessage({ id: 92, method: "session/new" });
  const liveDraft = emitted.pop()!.result as { sessionId: string };
  const finish = Promise.withResolvers<void>();
  channel.finishReply = finish.promise;
  channel.replies.push([psFrameThought, toolStatus(1)]);
  const identified = Promise.withResolvers<void>();
  liveWait = true;
  onToolUpdate = (tool, status) => {
    assert.notEqual(tool, "exec");
    if (tool === "wait" && status === "in_progress") identified.resolve();
  };
  const live = cold.handleMessage({
    id: 93, method: "session/prompt",
    params: { ...liveDraft, prompt: [{ type: "text", text: "Wait for results" }] },
  });
  try {
    const timeout = setTimeout(() => identified.reject(new Error("no live wait")), 2000);
    await identified.promise.finally(() => clearTimeout(timeout));
    for (const client of [cold, peer]) {
      assert.deepEqual(await listing(client), [[liveDraft.sessionId, "c_ps00000000000001"]]);
    }
    assert.equal(emitted.some(m => m.id === 93), false);
  } finally {
    finish.resolve();
    await live;
    liveWait = false;
    onToolUpdate = undefined;
  }
  await cold.handleMessage({ id: 94, method: "session/close", params: liveDraft });
  assert.deepEqual(await listing(peer), [["c_ps00000000000001", undefined]]);
  peer.close();

  // Completion-only frame, with a 40s execution and a late journal flush.
  await cold.handleMessage({ id: 95, method: "session/new" });
  const long = emitted.pop()!.result as { sessionId: string };
  const sent = Promise.withResolvers<string>();
  channel.onPrompt = sent.resolve;
  channel.beforeReply = undefined;
  channel.replies.push([toolStatus(4), psFrameTextDone]);
  const unhydrated = Promise.withResolvers<void>();
  onToolUpdate = (tool, status) => {
    if (tool === "tool" && status === "completed") unhydrated.resolve();
  };
  const longPrompt = cold.handleMessage({
    id: 96, method: "session/prompt",
    params: { ...long, prompt: [{ type: "text", text: "Watch" }] },
  });
  const label = (await sent.promise).split("\n").find(line => line.startsWith("// mekugi-chat:"));
  const timeout = setTimeout(() => unhydrated.reject(new Error("no terminal tool update")), 2000);
  await unhydrated.promise.finally(() => clearTimeout(timeout));
  onToolUpdate = undefined;
  const code = label + "\nawait tools.wait_command({ session_ids: [10] })";
  await writeFile(journal, JSON.stringify({
    startedMs: Date.now() - 40_000, finishedMs: Date.now(), code, output: "done",
  }));
  await longPrompt;
  assert.deepEqual(projected(emitted.filter(m => m.method === "session/update") as typeof updates).at(-1), [code, "done", undefined]);
  // A token-only ending carries the previous RID in the continuation,
  // but the previous turn's saved wait must not replace a fresh exec.
  liveWait = true;
  emitted.length = 0;
  const nextCode = label + "\ntext('new turn')";
  await writeFile(journal, JSON.stringify({ startedMs: Date.now(), code: nextCode, output: "new turn" }));
  channel.replies.push([toolStatus(4), wrapPsFrame(1, pbS(26, "AwAAAAAAAAAQTOKEN2"))]);
  await cold.handleMessage({
    id: 98, method: "session/prompt",
    params: { ...long, prompt: [{ type: "text", text: "Next" }] },
  });
  liveWait = false;
  assert.deepEqual(projected(emitted.filter(m => m.method === "session/update") as typeof updates).at(-1), [nextCode, "new turn", undefined]);
  await cold.handleMessage({ id: 97, method: "session/close", params: long });

  // A cancelled first prompt can leave a local receipt but no remote CID.
  await cold.handleMessage({ jsonrpc: "2.0", id: 68, method: "session/new" });
  const draft = emitted.pop()!.result as { sessionId: string };
  const firstPrompt = Promise.withResolvers<string>();
  channel.onPrompt = firstPrompt.resolve;
  channel.beforeReply = firstPrompt.promise.then(async (text) => {
    const marker = text.split("\n").find((line) => line.startsWith("// mekugi-chat:"));
    await writeFile(journal, JSON.stringify({
      startedMs: Date.now(), code: marker + "\ntext(1)", output: "private",
    }));
  });
  cancelOnReceipt = () => {
    void cold.handleMessage({ jsonrpc: "2.0", method: "session/cancel", params: draft });
  };
  channel.replies.push([toolStatus(1), toolStatus(4), psFrameTextDone]);
  await cold.handleMessage({
    jsonrpc: "2.0", id: 69, method: "session/prompt",
    params: { ...draft, prompt: [{ type: "text", text: "Start" }] },
  });
  cancelOnReceipt = undefined;
  assert.deepEqual(emitted.at(-1)?.result, { stopReason: "cancelled" });
  assert.equal((await readdir(receiptDir)).length, 1);
  cold.close();
  const afterCancel = makeJournalAdapter();
  await afterCancel.handleMessage({ jsonrpc: "2.0", id: 70, method: "session/close", params: draft });
  assert.deepEqual(emitted.at(-1)?.result, {});
  assert.deepEqual(await readdir(receiptDir), []);
  afterCancel.close();

  // 7. authenticate statusOnly & clear
  await adapter.handleMessage({
    jsonrpc: "2.0",
    id: 7,
    method: "authenticate",
    params: { statusOnly: true },
  });
  const statusResp = emitted.pop() as {
    result: { authenticated: boolean; email: string; accounts: { id: string }[] };
  };
  assert.equal(statusResp.result.authenticated, true);
  assert.equal(statusResp.result.email, "dev@example.com");
  assert.equal(statusResp.result.accounts.length, 1);

  // 8. selectBestGeminiAccount picks highest combined remaining 5h + weekly usage
  const best = selectBestGeminiAccount([
    {
      id: "low@example.com",
      connected: true,
      usage: {
        fiveHour: { usedPercent: 80, remainingPercent: 20 },
        weekly: { usedPercent: 50, remainingPercent: 50 },
        fetchedAt: 1,
      },
    },
    {
      id: "high@example.com",
      connected: true,
      usage: {
        fiveHour: { usedPercent: 10, remainingPercent: 90 },
        weekly: { usedPercent: 20, remainingPercent: 80 },
        fetchedAt: 1,
      },
    },
    {
      id: "offline@example.com",
      connected: false,
      usage: {
        fiveHour: { usedPercent: 0, remainingPercent: 100 },
        weekly: { usedPercent: 0, remainingPercent: 100 },
        fetchedAt: 1,
      },
    },
  ]);
  assert.equal(best?.id, "high@example.com");

  // 8a. selectBestGeminiAccount balances 5h remaining and never picks an exhausted 0% 5h account over an available one
  const balanced = selectBestGeminiAccount([
    {
      id: "zero5h@example.com",
      connected: true,
      usage: {
        fiveHour: { usedPercent: 100, remainingPercent: 0 },
        weekly: { usedPercent: 12, remainingPercent: 88 },
        fetchedAt: 1,
      },
    },
    {
      id: "mid5h@example.com",
      connected: true,
      usage: {
        fiveHour: { usedPercent: 63, remainingPercent: 37 },
        weekly: { usedPercent: 50, remainingPercent: 50 },
        fetchedAt: 1,
      },
    },
    {
      id: "high5h@example.com",
      connected: true,
      usage: {
        fiveHour: { usedPercent: 26, remainingPercent: 74 },
        weekly: { usedPercent: 80, remainingPercent: 20 },
        fetchedAt: 1,
      },
    },
  ]);
  assert.equal(balanced?.id, "high5h@example.com");
  const avoidsZero = selectBestGeminiAccount([
    {
      id: "zero5h@example.com",
      connected: true,
      usage: {
        fiveHour: { usedPercent: 100, remainingPercent: 0 },
        weekly: { usedPercent: 12, remainingPercent: 88 },
        fetchedAt: 1,
      },
    },
    {
      id: "mid5h@example.com",
      connected: true,
      usage: {
        fiveHour: { usedPercent: 63, remainingPercent: 37 },
        weekly: { usedPercent: 50, remainingPercent: 50 },
        fetchedAt: 1,
      },
    },
  ]);
  assert.equal(avoidsZero?.id, "mid5h@example.com");

  // 8b. authenticate with discoverAllAccounts discovers all /u/N slots, skips missing MCP, stops on wrap
  await adapter.handleMessage({
    jsonrpc: "2.0",
    id: 80,
    method: "authenticate",
    params: {
      cookies: "__Secure-1PSID=test; SAPISID=test; __Secure-1PAPISID=test; __Secure-3PAPISID=test",
      discoverAllAccounts: true,
    },
  });
  const discResp = emitted.pop() as {
    result: {
      authenticated: boolean;
      discoveredCount: number;
      connectedEmails: string[];
      skippedAccounts: Array<{ email: string; reason: string }>;
      accounts: Array<{ id: string; connected: boolean }>;
    };
  };
  assert.equal(discResp.result.authenticated, true);
  assert.equal(discResp.result.discoveredCount, 2);
  assert.deepEqual(discResp.result.connectedEmails, ["dev@example.com", "high@example.com"]);
  assert.equal(discResp.result.skippedAccounts.length, 2);
  assert.equal(discResp.result.skippedAccounts[0].email, "nomcp@example.com");
  assert.equal(discResp.result.skippedAccounts[1].email, "free@example.com");
  assert.match(discResp.result.skippedAccounts[1].reason, /Free plan excluded/i);
  assert.equal(discResp.result.accounts.length, 2);

  // A draft can have a different account from the current default.
  const rename = async (sessionId: string, title: string) => {
    await adapter.handleMessage({ id: 799, method: "session/set_title", params: { sessionId, title } });
    return emitted.pop();
  };
  const before = emitted.length;
  assert.ok((await rename(sid, "  "))?.error);
  assert.ok((await rename("c_unknown", "Wrong account"))?.error);
  assert.equal(renames.length, 0);
  assert.ok((await rename(sid, "Rejected"))?.error);
  assert.equal(emitted.length, before);
  assert.deepEqual((await rename(sid, "  Better title  "))?.result, { title: "Better title" });
  assert.deepEqual(renames[1], {
    slot: 0, payload: [null, [["title"]], ["c_ps00000000000001", "Better title"]],
  });
  assert.deepEqual(emitted.pop()?.params, {
    sessionId: sid, update: { sessionUpdate: "session_info_update", title: "Better title" },
  });

  // Dictation follows the chosen draft account or the loaded session, never the default.
  const speech = async (method: string, params: Record<string, unknown> = {}) => {
    await adapter.handleMessage({ id: 800, method: "dictation/" + method, params: { id: "mic", ...params } });
    return emitted.pop() as { result: unknown; error?: unknown };
  };
  assert.ok((await speech("open", { sessionId: "unknown" })).error);
  assert.ok((await speech("open", { accountId: "unknown" })).error);
  assert.deepEqual((await speech("open", { sessionId: sid })).result, { ready: true });
  await adapter.handleMessage({ method: "dictation/close", params: { id: "mic" } });
  assert.ok((await speech("send", { audio: ["AQIDBA=="] })).error);
  assert.deepEqual((await speech("open", { accountId: "high@example.com" })).result, { ready: true });
  assert.deepEqual(speechSlots, ["0", "2"]);
  assert.deepEqual((await speech("send", { audio: ["AQIDBA=="], stop: true })).result, {});
  const setup = parseProtoFields(Buffer.from(speechPosts[1]!.get("req0___data__")!, "base64"));
  assert.deepEqual([...setup.get(293100)![0] as Uint8Array], [21, 0, 0, 122, 70, 24, 0, 32, 1]);
  assert.equal(speechPosts[2]!.get("ofs"), "1");
  assert.equal(speechPosts[2]!.get("req0___data__"), "6o6PAQYKBAECAwQ=");
  assert.equal(speechPosts[2]!.get("req1___data__"), "GAE=");
  assert.deepEqual((await speech("read")).result, { text: "hello" });
  assert.deepEqual((await speech("read")).result, { text: "Hello." });
  assert.deepEqual((await speech("read")).result, { text: "Hello.", done: true });
  await adapter.handleMessage({ method: "dictation/close", params: { id: "mic" } });

  // 8b-2. authenticate with selectedAuthUsers syncs only chosen slots
  await adapter.handleMessage({
    jsonrpc: "2.0",
    id: 801,
    method: "authenticate",
    params: {
      cookies: "__Secure-1PSID=test; SAPISID=test; __Secure-1PAPISID=test; __Secure-3PAPISID=test",
      discoverAllAccounts: true,
      selectedAuthUsers: [2],
    },
  });
  const selResp = emitted.pop() as {
    result: {
      discoveredCount: number;
      connectedEmails: string[];
    };
  };
  assert.equal(selResp.result.discoveredCount, 1);
  assert.deepEqual(selResp.result.connectedEmails, ["high@example.com"]);

  // 8c. session/load on a stale gemini-draft: mapping whose remote cid returns hNvQHb code 5 recovers cleanly
  const staleDraftId = "gemini-draft:stale-code5-test";
  await (adapter as unknown as { draftMapStore: { setMapping: (d: string, c: string, a?: string) => Promise<void> } })
    .draftMapStore.setMapping(staleDraftId, "c_missing_code5", "dev@example.com");
  await adapter.handleMessage({
    jsonrpc: "2.0",
    id: 81,
    method: "session/load",
    params: { sessionId: staleDraftId },
  });
  const loadRecovered = emitted.pop() as {
    result?: { sessionId: string; configOptions: unknown[] };
    error?: unknown;
  };
  assert.equal(loadRecovered.error, undefined);
  assert.equal(loadRecovered.result?.sessionId, staleDraftId);
  assert.ok(Array.isArray(loadRecovered.result?.configOptions));
  const afterEntry = await (adapter as unknown as { draftMapStore: { resolveEntry: (d: string) => Promise<unknown> } })
    .draftMapStore.resolveEntry(staleDraftId);
  assert.equal(afterEntry, undefined);

  // 8d. Gemini Web confirmation card triggers session/request_permission and resumes on Allow
  emitted.length = 0;
  await adapter.handleMessage({ jsonrpc: "2.0", id: 82, method: "session/new" });
  const confirmSessResp = emitted.pop() as { result: { sessionId: string } };
  const confirmSessionId = confirmSessResp.result.sessionId;
  const url = "http://googleusercontent.com/action_card_content/confirm-uuid-1";
  const button = (label: string) => [...pbS(1, label), ...pbB(2, pbS(4, label))];
  const card = [
    ...pbS(2, "Ardia Browser"),
    ...pbS(3, "Let Gemini share info to complete your task?"),
    ...pbB(7, button("Allow")),
    ...pbB(9, button("Don't allow")),
    ...pbB(12, [...pbS(2, "Details"), ...pbS(3, "Tool: Browser repl\n• Code: test()")]),
  ];
  const entry = [...pbB(1, pbS(1, url)), ...pbB(154, card)];
  channel.replies.push(
    [wrapPsFrame(1, pbB(5, [...pbB(2, pbS(1, url)), ...pbB(13, pbB(35, entry))]))],
    [wrapPsFrame(1, pbB(5, pbB(2, pbS(1, "Approved and completed."))))],
  );
  const promptPromise = adapter.handleMessage({
    jsonrpc: "2.0",
    id: 83,
    method: "session/prompt",
    params: {
      sessionId: confirmSessionId,
      prompt: [{ type: "text", text: "Review this image" }, png],
    },
  });
  await Promise.race([permission.promise, promptPromise]);
  const permReq = emitted.find((m) => m.method === "session/request_permission") as {
    id: string;
    params: {
      toolCall?: { title?: string; kind?: string; rawInput?: { details?: string } };
      options?: Array<{ optionId: string; name: string; kind: string }>;
    };
  } | undefined;
  assert.ok(permReq, "expected session/request_permission to be emitted for confirmation card");
  assert.equal(permReq.params.toolCall?.title, "Let Gemini share info to complete your task?");
  assert.equal(permReq.params.toolCall?.kind, "Ardia Browser");
  assert.match(permReq.params.toolCall?.rawInput?.details ?? "", /Browser repl/);
  assert.deepEqual(
    permReq.params.options?.map((o) => ({ optionId: o.optionId, name: o.name, kind: o.kind })),
    [
      { optionId: "allow", name: "Allow", kind: "allow_once" },
      { optionId: "deny", name: "Don't allow", kind: "reject_once" },
    ],
  );
  await adapter.handleMessage({
    jsonrpc: "2.0",
    id: permReq.id,
    result: { outcome: { outcome: "selected", optionId: "allow" } },
  });
  await promptPromise;
  const confirmChunks = emitted
    .filter((m) => (m as { method?: string }).method === "session/update")
    .map((m) => (m as { params?: { update?: { sessionUpdate?: string; content?: { text?: string } } } }).params?.update)
    .filter((u) => u?.sessionUpdate === "agent_message_chunk")
    .map((u) => u?.content?.text ?? "")
    .join("");
  assert.equal(confirmChunks, "Approved and completed.");
  channel.checkTurn(-2, 1, [png.mimeType]);
  const resumed = channel.checkTurn(-1, 1);
  assert.equal(channel.text(-1), "Allow");
  assert.equal(stringField(child(resumed, 72), 1), "c_ps00000000000001");

  // 9. An image-only prompt uploads under the chosen secondary account.
  await adapter.handleMessage({
    jsonrpc: "2.0",
    id: 84,
    method: "session/new",
    params: { accountId: "high@example.com" },
  });
  const imageSession = emitted.pop()?.result as { sessionId: string };
  channel.replies.push([psFrameTextDone]);
  await adapter.handleMessage({
    jsonrpc: "2.0",
    id: 85,
    method: "session/prompt",
    params: { sessionId: imageSession.sessionId, prompt: [png] },
  });
  assert.deepEqual(emitted.at(-1)?.result, { stopReason: "end_turn" });
  channel.checkTurn(-1, 1, [png.mimeType]);
  assert.equal(visibleGeminiPrompt(channel.text(-1)), "");
  assert.deepEqual(channel.uploads.at(-1), {
    name: "image-1.png", data: png.data, mimeType: png.mimeType, authUser: "2", slot: "2",
  });

  await adapter.handleMessage({
    jsonrpc: "2.0",
    id: 8,
    method: "authenticate",
    params: { clear: true },
  });
  const clearResp = emitted.pop() as { result: { authenticated: boolean; cleared: boolean } };
  assert.equal(clearResp.result.authenticated, false);
  assert.equal(clearResp.result.cleared, true);

  // Verify workspace context injection & history stripping helpers
  const withWorkspace = prependWorkspaceContext("fix the bug", "/home/yusing/projects/demo");
  assert.equal(withWorkspace, "[Workspace: /home/yusing/projects/demo]\n\nfix the bug");
  assert.equal(
    prependWorkspaceContext("check /home/yusing/projects/demo/main.go", "/home/yusing/projects/demo"),
    "check /home/yusing/projects/demo/main.go",
  );
  assert.equal(
    visibleGeminiPrompt(
      "[Use Mekugi Devbox for shell, files, and figures]\n\n[Workspace: /home/yusing/projects/demo]\n\nfix the bug",
    ),
    "fix the bug",
  );

  // 10. /v1/processSession protobuf encode/decode & multi-turn WebChannel stream
  assert.equal(encodeProcessSessionDisconnect().length, 4);

  const decodedThought = decodeProcessSessionFrame(psFrameThought);
  assert.equal(decodedThought?.cid, "c_ps00000000000001");
  assert.equal(decodedThought?.thought, "Thinking step...");
  assert.equal(decodedThought?.done, false);
  const decodedDone = decodeProcessSessionFrame(psFrameTextDone);
  assert.equal(decodedDone?.done, true);
  assert.equal(decodedDone?.text, "Hello world");
  assert.equal(decodeProcessSessionFrame(psFrameToken)?.token, "AwAAAAAAAAAQTOKEN1");
  assert.equal(decodeProcessSessionFrame("noop"), null);

  const workspace = join(tempRoot, "project");
  const memories = join(tempRoot, ".agents", "memories");
  const globalDir = join(tempRoot, ".codex");
  await mkdir(workspace);
  await mkdir(memories, { recursive: true });
  await mkdir(globalDir);
  const instructions = [
    [join(memories, "CORE.md"), "Private core guidance\n<!-- public-config:omit -->\nKeep this too"],
    [join(memories, "INDEX.md"), "Memory index"],
    [join(globalDir, "AGENTS.md"), "Global guidance"],
    [join(workspace, "AGENTS.md"), "Project guidance 日本語"],
  ] as const;
  for (const [path, text] of instructions) await writeFile(path, text);

  const ps = new TaskChannel();
  const psServer = Bun.serve({
    port: 0,
    async fetch(req) {
      const url = new URL(req.url);
      if (url.pathname === "/app") {
        const html = `<html><script>WIZ_global_data={"SNlM0e":"tok_ps","cfb2h":"bl_ps","FdrFJe":"777","oPEP7c":"ps@example.com","d2zJAe":"api_key_ps","PI9WOb":"srv_tok_ps"}</script></html>`;
        return new Response(html, { status: 200, headers: { "content-type": "text/html" } });
      }
      if (url.pathname === "/_/BardChatUi/data/batchexecute") {
        const rpc = url.searchParams.get("rpcids") ?? "";
        if (rpc === "otAQ7b") {
          const helium = Array(18).fill(null);
          helium[0] = "56fdd199312815e2";
          helium[11] = "Helium";
          helium[17] = 1;
          const neon = Array(18).fill(null);
          neon[0] = "hash_neon";
          neon[11] = "Neon";
          neon[17] = 3;
          const payload: unknown[] = Array.from({ length: 18 }, () => null);
          payload[0] = 1;
          payload[15] = [helium, neon];
          payload[16] = [8];
          payload[17] = [19];
          return new Response(batchRpcBody("otAQ7b", payload), { status: 200 });
        }
        if (rpc === "hNvQHb") {
          const body = await req.text();
          const turn = (mode: number, prompt: string, files: unknown[] = []) => {
            const reply = Array(25).fill(null);
            reply[0] = [["rc_loaded", ["OK"]]];
            reply[24] = mode;
            return [["c_loaded", "r_loaded"], null, [[prompt, null, null, null, [[null, null, null, files]]]], reply];
          };
          if (body.includes("c_video")) {
            const history = turn(3, "Show me");
            const candidate = history[3][0][0];
            candidate[1] = ["Here\n\n" + videoMarker];
            const file = Array(12).fill(null);
            file[2] = "generated_video_123.mp4";
            file[7] = [null, "https://contribution.usercontent.google.com/clip?private=yes"];
            file[11] = "video/mp4";
            candidate[12] = [{ "60": [[[[file]]]] }];
            return new Response(batchRpcBody(rpc, [[history]]));
          }
          if (body.includes("c_images")) {
            const file = (name: string) => {
              const entry = Array(12).fill(null);
              entry[3] = "https://lh3.googleusercontent.com/" + name;
              entry[11] = "image/png";
              return entry;
            };
            return new Response(batchRpcBody(rpc, [[
              turn(3, "", [file("expired")]),
              turn(3, "", [file("green")]),
              turn(3, ps.text(0), [file("blue"), file("oversize"), file("redirect"), file("green")]),
            ]]));
          }
          const unavailable = body.includes("c_unavailable");
          const turns = [
            turn(unavailable ? 99 : 3, ps.text(1)),
            turn(unavailable ? 3 : 1, ps.text(0)),
          ];
          return new Response(batchRpcBody(rpc, [turns]));
        }
        if (rpc === "SFvMZb") {
          const rows = [["devbox-1", null, "Mekugi Devbox", "Remote V8 devbox", null, null, [1]]];
          return new Response(batchRpcBody(rpc, [rows]));
        }
        return new Response(batchRpcBody(rpc, []), { status: 200 });
      }
      return ps.handle(req);
    },
  });
  const psOrigin = `http://127.0.0.1:${psServer.port}`;
  const makeAdapter = () => new GeminiAcpAdapter({
    draftSessionsFile: join(tempRoot, "ps-drafts.json"),
    instructionHome: tempRoot,
    devboxJournalPath: journal,
    cookieFile: "",
    endpoints: {
      geminiOrigin: psOrigin,
      processSessionUrl: `${psOrigin}/v1/processSession`,
      uploadUrl: `${psOrigin}/upload`,
      rotatePageUrl: `${origin}/RotateCookiesPage`,
      rotateCookiesUrl: `${origin}/RotateCookies`,
    },
    emit: (msg) => emitted.push(msg),
  });
  const psAdapter = makeAdapter();
  try {
    await psAdapter.handleMessage({
      jsonrpc: "2.0",
      id: 1,
      method: "authenticate",
      params: { cookies: "SAPISID=abc123; __Secure-1PSID=psid_1" },
    });
    assert.equal(emitted.pop()?.error, undefined);
    await psAdapter.handleMessage({
      jsonrpc: "2.0", id: 2, method: "session/new", params: { cwd: workspace },
    });
    const { sessionId } = emitted.pop()?.result as { sessionId: string };
    await psAdapter.handleMessage({
      jsonrpc: "2.0",
      id: 3,
      method: "session/set_config_option",
      params: { sessionId, configId: "model", value: "3" },
    });
    assert.equal(emitted.pop()?.error, undefined);
    setSystemTime(new Date("2026-01-01T00:00:00.123Z"));
    for (const [turn, text] of ["Say hello", "Follow up"].entries()) {
      const sentAt = Date.now();
      emitted.length = 0;
      await psAdapter.handleMessage({
        jsonrpc: "2.0",
        id: 4 + turn,
        method: "session/prompt",
        params: {
          sessionId,
          prompt: [{ type: "text", text }, ...(turn === 0 ? [png, jpeg, clip, audio, note] : [])],
        },
      });
      const response = emitted.pop();
      assert.equal(response?.error, undefined);
      assert.deepEqual(response?.result, { stopReason: "end_turn" });
      const chunks = emitted.filter((m) => m.method === "session/update") as typeof updates;
      const content = (kind: string) =>
        chunks
          .filter((u) => u.params.update.sessionUpdate === kind)
          .map((u) => u.params.update.content?.text);
      assert.deepEqual(content("agent_thought_chunk"), ["Thinking step..."]);
      assert.deepEqual(content("agent_message_chunk"), ["Hello", " ", "world\n\n"]);

      for (const [path, body] of instructions) {
        assert.equal(ps.text(turn).includes(path), turn === 0);
        assert.equal(ps.text(turn).includes(body), turn === 0);
        assert.ok(!JSON.stringify(emitted).includes(path));
      }
      assert.equal(ps.text(turn).includes("[Use Mekugi Devbox for shell, files, and figures]"), turn === 0);
      assert.equal(ps.text(turn).includes(`[Workspace: ${workspace}]`), turn === 0);
      assert.equal(ps.text(turn).includes("<mekugi-session-context>"), turn === 0);
      assert.equal(/^\/\/ mekugi-chat:[0-9a-f]{24}$/m.test(ps.text(turn)), turn === 0);
      assert.equal(ps.text(turn).includes("Never dump base64 or binary blobs via text()"), turn === 0);
      assert.equal(visibleGeminiPrompt(ps.text(turn)), text);

      ps.checkTurn(turn, 3, turn === 0 ? [
        png.mimeType, jpeg.mimeType,
        { name: "clip.mov", mimeType: clip.resource.mimeType },
        { name: "voice.wav", mimeType: audio.mimeType },
        { name: "note.txt", mimeType: note.resource.mimeType },
      ] : []);
      const timing = child(ps.headers[turn]!, 20);
      const timestamp = parseProtoFields(timing.get(2)![0] as Uint8Array);
      assert.deepEqual(timestamp.get(1), [Math.floor(sentAt / 1000)]);
      assert.deepEqual(timestamp.get(2), [123_000_000]);
    }
    assert.equal(ps.setups.length, 2);
    assert.deepEqual(ps.uploads, [
      { name: "image-1.png", data: png.data, mimeType: png.mimeType, authUser: null, slot: "0" },
      { name: "image-2.jpeg", data: jpeg.data, mimeType: jpeg.mimeType, authUser: null, slot: "0" },
      { name: "clip.mov", data: clip.resource.blob, mimeType: clip.resource.mimeType, authUser: null, slot: "0" },
      { name: "voice.wav", data: audio.data, mimeType: audio.mimeType, authUser: null, slot: "0" },
      { name: "note.txt", data: "aGVsbG8=", mimeType: "text/plain", authUser: null, slot: "0" },
    ]);
    for (const setup of ps.setups) {
      assert.equal(stringField(child(setup, 1), 2), "hash_neon");
    }
    const continuation = child(ps.setups[1]!, 8, 5, 1, 72);
    assert.equal(stringField(continuation, 1), "c_ps00000000000001");
    assert.equal(stringField(continuation, 8), "AwAAAAAAAAAQTOKEN1");
    assert.equal(ps.cancels, 0);
    assert.equal(ps.disconnects, 2);
    assert.equal(ps.terminates, 2);

    const rejection = "I'm having a hard time fulfilling your request. Can I help you with something else instead?";
    for (const finalText of [rejection, "OK"]) {
      ps.replies.push([rejection, finalText].map((text, index) =>
        wrapPsFrame(index, pbB(5, pbB(2, pbS(1, text)))),
      ));
      emitted.length = 0;
      await psAdapter.handleMessage({
        jsonrpc: "2.0",
        id: 6,
        method: "session/prompt",
        params: { sessionId, prompt: [{ type: "text", text: "Reply with just: OK" }] },
      });
      const response = emitted.pop();
      const chunks = emitted.filter((m) => m.method === "session/update") as typeof updates;
      const messages = chunks
        .filter((u) => u.params.update.sessionUpdate === "agent_message_chunk")
        .map((u) => u.params.update.content?.text);
      if (finalText === rejection) {
        const error = response?.error as { code: number; message: string };
        assert.equal(error.code, -32000);
        assert.ok(error.message.includes("Neon"));
        assert.ok(error.message.includes(rejection));
        assert.deepEqual(messages, []);
      } else {
        assert.deepEqual(response?.result, { stopReason: "end_turn" });
        assert.deepEqual(messages, ["OK"]);
      }
    }
    assert.equal(ps.setups.length, 4);
    assert.equal(ps.disconnects, 4);
    assert.equal(ps.terminates, 4);

    for (const [cid, mode] of [["c_loaded", "3"], ["c_unavailable", "1"]]) {
      emitted.length = 0;
      await psAdapter.handleMessage({
        jsonrpc: "2.0",
        id: 7,
        method: "session/load",
        params: { sessionId: cid },
      });
      const loaded = emitted.pop()?.result as {
        configOptions: { id: string; currentValue: string }[];
      };
      assert.equal(loaded.configOptions.find((c) => c.id === "model")?.currentValue, mode);
      const replay = emitted.filter((m) => m.method === "session/update") as typeof updates;
      assert.deepEqual(
        replay.filter((u) => u.params.update.sessionUpdate === "user_message_chunk")
          .map((u) => u.params.update.content?.text),
        ["Say hello", "Follow up"],
      );
    }

    const originalFetch = globalThis.fetch;
    const requested: string[] = [];
    try {
      globalThis.fetch = Object.assign(async (input: Parameters<typeof fetch>[0], init?: RequestInit) => {
        const url = new URL(input instanceof Request ? input.url : input);
        if (url.origin === psOrigin || url.origin === origin) return originalFetch(input, init);
        requested.push(url.hostname + url.pathname + ":" + url.searchParams.get("authuser"));
        const headers = { "content-type": "image/png" };
        switch (url.pathname) {
          case "/clip":
            return new Response("movie", { headers: { "content-type": "video/mp4" } });
          case "/blue=s512":
            return Response.redirect("https://lh3.google.com/blue?authuser=9");
          case "/blue":
            return new Response("blue", { headers });
          case "/green=s512":
            return new Response("green", { headers });
          case "/oversize=s512":
            return new Response(new Uint8Array((1 << 20) + 1), { headers });
          case "/redirect=s512":
            return Response.redirect("https://untrusted.invalid/private");
          default:
            return new Response("", { status: 404 });
        }
      }, originalFetch);
      emitted.length = 0;
      await psAdapter.handleMessage({
        jsonrpc: "2.0", id: 71, method: "session/load", params: { sessionId: "c_images" },
      });
      assert.equal(emitted.pop()?.error, undefined);
      const replay = emitted.filter((m) => m.method === "session/update") as typeof updates;
      const image = (color: string) => ({
        type: "image", mimeType: "image/png", data: Buffer.from(color).toString("base64"),
      });
      assert.deepEqual(replay.map(({ params }) => params.update.content), [
        image("blue"), image("green"), { type: "text", text: "Say hello" },
        { type: "text", text: "OK" },
        image("green"), { type: "text", text: "OK" },
        { type: "text", text: "[Image unavailable]" }, { type: "text", text: "OK" },
      ]);
      assert.ok(requested.includes("lh3.google.com/blue:0"));
      assert.ok(requested.every((s) => !s.includes("untrusted") && s.endsWith(":0")));
      assert.ok(!JSON.stringify(emitted).includes("googleusercontent.com"));

      emitted.length = 0;
      await psAdapter.handleMessage({
        jsonrpc: "2.0", id: 72, method: "session/load", params: { sessionId: "c_video" },
      });
      assert.ok(!JSON.stringify(emitted).includes("private=yes"));
      const events = emitted.filter((m) => m.method === "session/update") as typeof updates;
      assert.equal(events.at(-1)?.params.update.content?.text, "Here\n\n" + videoRef);
      for (const sessionId of ["c_images", "c_video"]) {
        await psAdapter.handleMessage({
          jsonrpc: "2.0", id: 73, method: "session/video",
          params: { sessionId, path: "gemini-video/123.mp4" },
        });
        const result = emitted.pop();
        if (sessionId === "c_images") assert.ok(result?.error);
        else assert.deepEqual(result?.result, {
          mimeType: "video/mp4", data: Buffer.from("movie").toString("base64"),
        });
      }
      assert.deepEqual(requested.filter((s) => s.includes("/clip")), [
        "contribution.usercontent.google.com/clip:0",
      ]);
    } finally {
      globalThis.fetch = originalFetch;
    }

    const linked = join(tempRoot, "linked");
    await mkdir(linked);
    const outside = join(tempRoot, "outside");
    await mkdir(outside);
    await writeFile(join(outside, "AGENTS.md"), "Do not upload this");
    await symlink(join(outside, "AGENTS.md"), join(linked, "AGENTS.md"));
    const nested = join(linked, "nested");
    await symlink(outside, nested);
    for (const cwd of [linked, nested]) {
      await psAdapter.handleMessage({
        jsonrpc: "2.0", id: 8, method: "session/new", params: { cwd },
      });
      const draft = emitted.pop()?.result as { sessionId: string };
      await psAdapter.handleMessage({
        jsonrpc: "2.0", id: 9, method: "session/prompt",
        params: { sessionId: draft.sessionId, prompt: [{ type: "text", text: "Hello" }] },
      });
      assert.equal(emitted.pop()?.error, undefined);
      ps.checkTurn(-1, 1);
      assert.ok(ps.text(-1).includes("Global guidance"));
      assert.ok(!ps.text(-1).includes("Do not upload this"));
    }

    await psAdapter.handleMessage({
      jsonrpc: "2.0", id: 80, method: "session/new",
      params: { cwd: workspace, geminiContext: false },
    });
    const plain = emitted.pop()?.result as { sessionId: string; geminiContext: boolean };
    assert.equal(plain.geminiContext, false);
    const reopened = makeAdapter();
    try {
      for (const [turn, client] of [psAdapter, psAdapter, reopened].entries()) {
        if (client === reopened) {
          await client.handleMessage({
            jsonrpc: "2.0", id: 81, method: "authenticate",
            params: { cookies: "SAPISID=abc123; __Secure-1PSID=psid_1" },
          });
          assert.equal(emitted.pop()?.error, undefined);
          await client.handleMessage({
            jsonrpc: "2.0", id: 82, method: "session/load", params: { sessionId: plain.sessionId },
          });
          assert.equal(emitted.pop()?.error, undefined);
        }
        const text = `Plain message ${turn}`;
        await client.handleMessage({
          jsonrpc: "2.0", id: 83 + turn, method: "session/prompt",
          params: { sessionId: plain.sessionId, prompt: [{ type: "text", text }] },
        });
        assert.equal(emitted.pop()?.error, undefined);
        assert.equal(ps.text(-1), text);
      }
    } finally {
      reopened.close();
    }

    // A late model identity must gate even the draft mapping.
    const prompt = {
      id: 98, method: "session/prompt",
      params: { sessionId, prompt: [{ type: "text", text: "Try Neon" }, jpeg] },
    };
    const retryBefore = ps.prompts.length;
    const cancelsBefore = ps.cancels;
    const uploads = ps.uploads.length;
    // Keep the reset relative to the controlled clock, not network latency.
    setSystemTime(Date.now());
    const resetAt = new Date(Date.now() + 100).toISOString();
    ps.quota = { pools: [
      { poolType: "GXU_FIVE_HOURLY", percentageUsed: 1, gxu: { windowRefreshesAt: resetAt } },
      { poolType: "GXU_WEEKLY", percentageUsed: 0.45 },
    ] };
    ps.omitModel = true;
    ps.replies.push([
      wrapPsFrame(0, [
        ...pbB(2, [...pbS(1, "c_wrong"), ...pbS(2, "r_wrong")]),
        ...pbB(5, pbB(2, pbS(1, "Wrong answer"))),
      ]),
      wrapPsFrame(1, [...pbS(40, "56fdd199312815e2"), ...pbS(43, "Helium")]),
    ], [psFrameText1, wrapPsFrame(0, pbS(40, "hash_neon")), psFrameTextDone]);
    emitted.length = 0;
    await psAdapter.handleMessage(prompt);
    assert.deepEqual(emitted.pop()?.result, { stopReason: "end_turn" });
    assert.equal(ps.prompts.length, retryBefore + 2);
    assert.equal(ps.uploads.length, uploads + 1);
    assert.equal(ps.text(-1), ps.text(-2));
    for (const i of [-1, -2]) {
      const attempt = ps.checkTurn(i, 3, [jpeg.mimeType]);
      assert.equal(stringField(child(attempt, 72), 1), "c_ps00000000000001");
      assert.equal(stringField(child(ps.setups.at(i)!, 1), 2), "hash_neon");
    }
    assert.match(JSON.stringify(emitted), /Helium.*Retrying Neon/);
    assert.ok(JSON.stringify(emitted).includes(resetAt));
    assert.doesNotMatch(JSON.stringify(emitted), /Wrong answer|tool_call/);
    assert.match(JSON.stringify(emitted), /Hello/);
    assert.equal(ps.cancels, cancelsBefore + 1);

    // Name-only Helium downgrade (without modelHash) is also rejected and cancelled server-side
    const nameDowngradeCancels = ps.cancels;
    ps.replies.push(
      [wrapPsFrame(0, [...pbS(43, "Helium"), ...pbB(5, pbB(2, pbS(1, "Helium text")))])],
      [psFrameText1, wrapPsFrame(0, pbS(40, "hash_neon")), psFrameTextDone],
    );
    emitted.length = 0;
    await psAdapter.handleMessage(prompt);
    assert.deepEqual(emitted.pop()?.result, { stopReason: "end_turn" });
    assert.equal(ps.cancels, nameDowngradeCancels + 1);
    assert.doesNotMatch(JSON.stringify(emitted), /Helium text/);

    // Buffered tool calls may have changed remote state even though the
    // adapter has not shown them. Do not execute the prompt twice.
    const attempts = ps.headers.length;
    ps.replies.push([toolStatus(4), wrapPsFrame(1, pbS(40, "hash_other"))]);
    emitted.length = 0;
    await psAdapter.handleMessage(prompt);
    assert.match(JSON.stringify(emitted.pop()?.error), /tool may have run/);
    assert.equal(ps.headers.length, attempts + 1);
    assert.doesNotMatch(JSON.stringify(emitted), /tool_call/);

    ps.replies.push([psFrameTextDone]);
    emitted.length = 0;
    await psAdapter.handleMessage(prompt);
    assert.match(JSON.stringify(emitted.pop()?.error), /did not identify/);
    assert.doesNotMatch(JSON.stringify(emitted), /Hello/);
    ps.omitModel = false;

    // A channel limit pauses until the latest exhausted pool; cancellation
    // must release the prompt without submitting it again.
    const weekly = new Date(Date.now() + 86400000).toISOString();
    ps.quota.pools[1] = {
      poolType: "GXU_WEEKLY", percentageUsed: 1, gxu: { windowRefreshesAt: weekly },
    };
    ps.rejectLimit = true;
    emitted.length = 0;
    const waiting = psAdapter.handleMessage(prompt);
    for (let i = 0; i < 100 && !emitted.length; i++) await Bun.sleep(10);
    assert.ok(JSON.stringify(emitted).includes(weekly));
    await psAdapter.handleMessage({ id: 99, method: "session/cancel", params: { sessionId } });
    await waiting;
    assert.deepEqual(emitted.find(m => m.id === 98)?.result, { stopReason: "cancelled" });
    ps.rejectLimit = false;
    ps.quota = undefined;

    // Auto-continue: sentinel-only after tool call suppresses marker and continues seamlessly
    {
      const mkText = (done: number, text: string) =>
        wrapPsFrame(done, [
          ...pbB(2, [...pbS(1, "c_ps00000000000001"), ...pbS(2, "r_ps_ac")]),
          ...pbB(5, [...pbS(1, "rc_ps_ac"), ...pbB(2, pbS(1, text))]),
          ...(done ? pbS(26, "tok_ac") : []),
        ]);
      const beforePrompts = ps.prompts.length;
      ps.replies.push(
        [toolStatus(4), mkText(0, "[mek"), mkText(0, "[mekugi:continue]"), mkText(1, "[mekugi:continue]")],
        [mkText(0, "All done."), mkText(1, "All done.")],
      );
      emitted.length = 0;
      await psAdapter.handleMessage({
        jsonrpc: "2.0",
        id: 101,
        method: "session/prompt",
        params: { sessionId, prompt: [{ type: "text", text: "Run long job" }] },
      });
      assert.deepEqual(emitted.pop()?.result, { stopReason: "end_turn" });
      assert.equal(ps.prompts.length, beforePrompts + 2);
      assert.ok(!ps.text(-2).includes("<mekugi-session-context>"));
      assert.equal(visibleGeminiPrompt(ps.text(-1)), "Continue.");
      assert.ok(ps.text(-1).includes("[mekugi:auto-continue]"));
      const msgText = emitted
        .filter((m) => m.method === "session/update" && (m.params as { update?: { sessionUpdate?: string } })?.update?.sessionUpdate === "agent_message_chunk")
        .map((m) => (m.params as { update: { content: { text: string } } }).update.content.text)
        .join("");
      assert.equal(msgText, "All done.");
    }

    // Auto-continue: brief progress note + trailing sentinel keeps note and separates next segment
    {
      const mkText = (done: number, text: string) =>
        wrapPsFrame(done, [
          ...pbB(2, [...pbS(1, "c_ps00000000000001"), ...pbS(2, "r_ps_ac2")]),
          ...pbB(5, [...pbS(1, "rc_ps_ac2"), ...pbB(2, pbS(1, text))]),
          ...(done ? pbS(26, "tok_ac2") : []),
        ]);
      const beforePrompts = ps.prompts.length;
      ps.replies.push(
        [toolStatus(4), mkText(0, "Checked 3 files.\n[mek"), mkText(1, "Checked 3 files.\n[mekugi:continue]")],
        [mkText(0, "Fixed the bug."), mkText(1, "Fixed the bug.")],
      );
      emitted.length = 0;
      await psAdapter.handleMessage({
        jsonrpc: "2.0",
        id: 102,
        method: "session/prompt",
        params: { sessionId, prompt: [{ type: "text", text: "Check and fix" }] },
      });
      assert.deepEqual(emitted.pop()?.result, { stopReason: "end_turn" });
      assert.equal(ps.prompts.length, beforePrompts + 2);
      const msgText = emitted
        .filter((m) => m.method === "session/update" && (m.params as { update?: { sessionUpdate?: string } })?.update?.sessionUpdate === "agent_message_chunk")
        .map((m) => (m.params as { update: { content: { text: string } } }).update.content.text)
        .join("");
      assert.equal(msgText, "Checked 3 files.\n\nFixed the bug.");
    }

    // Auto-continue guard: without any tool call in the segment, do not auto-continue and keep text verbatim
    {
      const mkText = (done: number, text: string) =>
        wrapPsFrame(done, [
          ...pbB(2, [...pbS(1, "c_ps00000000000001"), ...pbS(2, "r_ps_no_tool")]),
          ...pbB(5, [...pbS(1, "rc_ps_no_tool"), ...pbB(2, pbS(1, text))]),
          ...(done ? pbS(26, "tok_no_tool") : []),
        ]);
      const beforePrompts = ps.prompts.length;
      ps.replies.push([mkText(1, "[mekugi:continue]")]);
      emitted.length = 0;
      await psAdapter.handleMessage({
        jsonrpc: "2.0",
        id: 103,
        method: "session/prompt",
        params: { sessionId, prompt: [{ type: "text", text: "Echo the marker" }] },
      });
      assert.deepEqual(emitted.pop()?.result, { stopReason: "end_turn" });
      assert.equal(ps.prompts.length, beforePrompts + 1);
      const msgText = emitted
        .filter((m) => m.method === "session/update" && (m.params as { update?: { sessionUpdate?: string } })?.update?.sessionUpdate === "agent_message_chunk")
        .map((m) => (m.params as { update: { content: { text: string } } }).update.content.text)
        .join("");
      assert.equal(msgText, "[mekugi:continue]");
    }

    // Auto-continue guard: cap at 3 auto-continues per user prompt (4 total turns) and strip marker
    {
      const mkText = (done: number, text: string) =>
        wrapPsFrame(done, [
          ...pbB(2, [...pbS(1, "c_ps00000000000001"), ...pbS(2, "r_ps_cap")]),
          ...pbB(5, [...pbS(1, "rc_ps_cap"), ...pbB(2, pbS(1, text))]),
          ...(done ? pbS(26, "tok_cap") : []),
        ]);
      const beforePrompts = ps.prompts.length;
      for (let i = 1; i <= 4; i++) {
        ps.replies.push([toolStatus(4), mkText(1, `Part ${i}.\n[mekugi:continue]`)]);
      }
      emitted.length = 0;
      await psAdapter.handleMessage({
        jsonrpc: "2.0",
        id: 104,
        method: "session/prompt",
        params: { sessionId, prompt: [{ type: "text", text: "Infinite task" }] },
      });
      assert.deepEqual(emitted.pop()?.result, { stopReason: "end_turn" });
      assert.equal(ps.prompts.length, beforePrompts + 4);
      const msgText = emitted
        .filter((m) => m.method === "session/update" && (m.params as { update?: { sessionUpdate?: string } })?.update?.sessionUpdate === "agent_message_chunk")
        .map((m) => (m.params as { update: { content: { text: string } } }).update.content.text)
        .join("");
      assert.equal(msgText, "Part 1.\n\nPart 2.\n\nPart 3.\n\nPart 4.");
    }

    // Reopen a stale empty handshake, but never resend a submitted image.
    const headersBefore = ps.headers.length;
    const promptsBefore = ps.prompts.length;
    const uploadsBefore = ps.uploads.length;
    ps.rejectOpen = true;
    ps.rejectPoll = Promise.withResolvers<void>();
    await psAdapter.handleMessage({
      jsonrpc: "2.0",
      id: 10,
      method: "session/prompt",
      params: { sessionId, prompt: [{ type: "text", text: "Now this one" }, jpeg] },
    });
    const failure = emitted.pop()?.error as { code: number; message: string };
    assert.equal(failure.code, -32001);
    assert.match(failure.message, /processSession rejected \(HTTP 403\)/);
    assert.equal(ps.headers.length, headersBefore + 2);
    assert.equal(ps.uploads.length, uploadsBefore + 1);
    assert.equal(ps.prompts.length, promptsBefore + 1);
    const followUp = ps.checkTurn(-1, 3, [jpeg.mimeType]);
    assert.equal(stringField(child(followUp, 72), 1), "c_ps00000000000001");
    assert.equal(visibleGeminiPrompt(ps.text(-1)), "Now this one");
  } finally {
    setSystemTime();
    psAdapter.close();
    psServer.stop(true);
  }

  adapter.close();
  console.log(
    "PASS: GeminiAcpAdapter init, Devbox MCP gate, live thoughts/tools, multi-account selection, status/clear, Neon Task streaming, and figure pass-through",
  );
} finally {
  setSystemTime();
  server.stop(true);
  await rm(tempRoot, { recursive: true, force: true });
}
