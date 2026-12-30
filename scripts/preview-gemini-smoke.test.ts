import { afterEach, describe, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  AppServerRpcClient,
  evaluateSmokeReport,
  extractListedItems,
  isTurnBridge,
  matchesProcessArgv,
  parseArgs,
  resolveAppServerProcess,
  summarizeItems,
  UnixWebSocket,
  verifyBinaryHash,
} from "./preview-gemini-smoke";

const cleanupDirs: string[] = [];

afterEach(() => {
  for (const dir of cleanupDirs.splice(0)) {
    rmSync(dir, { recursive: true, force: true });
  }
});

function makeTempDir(): string {
  const dir = mkdtempSync(join(tmpdir(), "gemini-preview-smoke-"));
  cleanupDirs.push(dir);
  return dir;
}

function encodeServerFrame(opcode: number, payload: Buffer): Buffer {
  let header: Buffer;
  if (payload.length < 126) {
    header = Buffer.alloc(2);
    header[0] = 0x80 | opcode;
    header[1] = payload.length;
  } else {
    header = Buffer.alloc(4);
    header[0] = 0x80 | opcode;
    header[1] = 126;
    header.writeUInt16BE(payload.length, 2);
  }
  return Buffer.concat([header, payload]);
}

function startFakeUnixWsServer(
  socketPath: string,
  onText: (text: string, reply: (msg: string) => void) => void,
): Promise<net.Server> {
  return new Promise((resolvePromise, rejectPromise) => {
    const server = net.createServer((sock) => {
      let upgraded = false;
      let buf = Buffer.alloc(0);
      sock.on("data", (chunk: Buffer) => {
        buf = Buffer.concat([buf, chunk]);
        if (!upgraded) {
          const end = buf.indexOf("\r\n\r\n");
          if (end === -1) return;
          const headers = buf.subarray(0, end).toString("utf8");
          buf = buf.subarray(end + 4);
          const keyLine = headers
            .split("\r\n")
            .find((l) => l.toLowerCase().startsWith("sec-websocket-key:"));
          const key = keyLine!.split(":").slice(1).join(":").trim();
          const accept = createHash("sha1")
            .update(key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")
            .digest("base64");
          sock.write(
            [
              "HTTP/1.1 101 Switching Protocols",
              "Upgrade: websocket",
              "Connection: Upgrade",
              `Sec-WebSocket-Accept: ${accept}`,
              "",
              "",
            ].join("\r\n"),
          );
          upgraded = true;
        }
        while (buf.length >= 2) {
          const b1 = buf[1];
          const masked = (b1 & 0x80) !== 0;
          let len = b1 & 0x7f;
          let offset = 2;
          if (len === 126) {
            if (buf.length < 4) return;
            len = buf.readUInt16BE(2);
            offset = 4;
          }
          const maskLen = masked ? 4 : 0;
          if (buf.length < offset + maskLen + len) return;
          const payload = Buffer.from(buf.subarray(offset + maskLen, offset + maskLen + len));
          if (masked) {
            const mask = buf.subarray(offset, offset + 4);
            for (let i = 0; i < payload.length; i++) payload[i] ^= mask[i & 3];
          }
          const opcode = buf[0] & 0x0f;
          buf = buf.subarray(offset + maskLen + len);
          if (opcode === 0x8) {
            sock.end();
            return;
          }
          if (opcode === 0x1) {
            onText(payload.toString("utf8"), (msg) => {
              sock.write(encodeServerFrame(0x1, Buffer.from(msg, "utf8")));
            });
          }
        }
      });
    });
    server.on("error", rejectPromise);
    server.listen(socketPath, () => resolvePromise(server));
  });
}

describe("preview-gemini-smoke", () => {
  test("UnixWebSocket + AppServerRpcClient round-trips RPC and large notifications", async () => {
    const dir = makeTempDir();
    const sockPath = join(dir, "control.sock");
    const longDelta = "x".repeat(400);
    const server = await startFakeUnixWsServer(sockPath, (raw, reply) => {
      const msg = JSON.parse(raw);
      if (msg.method === "initialize") {
        reply(JSON.stringify({ jsonrpc: "2.0", id: msg.id, result: { ok: true } }));
        reply(
          JSON.stringify({
            jsonrpc: "2.0",
            method: "item/reasoning/summaryTextDelta",
            params: { threadId: "t1", delta: longDelta },
          }),
        );
      }
    });

    try {
      const ws = await UnixWebSocket.connect(sockPath, "/rpc");
      const rpc = new AppServerRpcClient(ws);
      const deltas: string[] = [];
      let resolveDelta!: () => void;
      const gotDelta = new Promise<void>((r) => {
        resolveDelta = r;
      });
      rpc.onNotification((method, params) => {
        if (method === "item/reasoning/summaryTextDelta") {
          deltas.push(String(params.delta));
          resolveDelta();
        }
      });
      const [res] = await Promise.all([rpc.request("initialize", {}), gotDelta]);
      expect(res.ok).toBe(true);
      expect(deltas).toEqual([longDelta]);
      rpc.close();
    } finally {
      server.close();
    }
  });

  test("verifyBinaryHash detects matching and stale binaries", () => {
    const dir = makeTempDir();
    const built = join(dir, "built-bin");
    const runningSame = join(dir, "running-same");
    const runningStale = join(dir, "running-stale");
    writeFileSync(built, "binary-v2");
    writeFileSync(runningSame, "binary-v2");
    writeFileSync(runningStale, "binary-v1");

    const okRes = verifyBinaryHash("mekugi-app-server", built, { pid: 100, exePath: runningSame });
    expect(okRes.ok).toBe(true);

    const staleRes = verifyBinaryHash("mekugi-app-server", built, {
      pid: 101,
      exePath: runningStale,
    });
    expect(staleRes.ok).toBe(false);
    expect(staleRes.error).toContain("hash mismatch");

    const missingRes = verifyBinaryHash("turn bridge", built, undefined);
    expect(missingRes.ok).toBe(false);
    expect(missingRes.error).toContain("no running");

    const urlWithoutPid = resolveAppServerProcess({ url: "ws://127.0.0.1:7789/api/control" });
    expect(urlWithoutPid.kind).toBe("missing");
    const urlCheck = verifyBinaryHash("mekugi-app-server", built, urlWithoutPid);
    expect(urlCheck.ok).toBe(false);
    expect(urlCheck.error).toContain("--app-server-pid");

    const ambigCheck = verifyBinaryHash("turn bridge", built, {
      kind: "ambiguous",
      pids: [10, 20],
      reason: "multiple turn bridge processes matched (pids: 10, 20)",
    });
    expect(ambigCheck.ok).toBe(false);
    expect(ambigCheck.error).toContain("multiple");

    // Wrapper invocations carrying binary/socket paths as flags must not match as the daemon.
    expect(
      matchesProcessArgv(
        [
          "just",
          "preview-gemini-smoke",
          "--app-server-bin",
          "/tmp/mekugi-gemini-preview/mekugi-app-server",
          "--socket",
          "/tmp/mekugi-gemini-preview/app-server-control.sock",
        ],
        "mekugi-app-server",
        ["/tmp/mekugi-gemini-preview/app-server-control.sock"],
      ),
    ).toBe(false);
    expect(
      matchesProcessArgv(
        [
          "/tmp/mekugi-gemini-preview/mekugi-app-server",
          "--managed-daemon",
          "--listen",
          "unix:///tmp/mekugi-gemini-preview/app-server-control.sock",
        ],
        "mekugi-app-server",
        ["/tmp/mekugi-gemini-preview/app-server-control.sock"],
      ),
    ).toBe(true);
    const binary = "/usr/bin/mekugi-app-server";
    expect(isTurnBridge([binary, "--managed-daemon", "--listen", "unix:///app.sock"])).toBe(false);
    expect(isTurnBridge(["just", binary, "--turn-bridge-listen", "127.0.0.1:88"])).toBe(false);
    expect(isTurnBridge([binary, "--turn-bridge-listen", "127.0.0.1:88"])).toBe(true);
    expect(isTurnBridge([binary, "--turn-bridge-listen=127.0.0.1:88"])).toBe(true);
  });

  test("a named MCP must succeed live and survive reload, not just appear in the reply", () => {
    const opts = parseArgs(["--expect-mcp", "probe/echo", "--prompt", "Call probe/echo"]);
    expect(opts.expectMcp).toBe("probe/echo");
    expect(() => parseArgs(["--expect-mcp", "echo"])).toThrow("SERVER/TOOL");
    expect(() => parseArgs(["--expect-mcp", "probe/echo"])).toThrow("--prompt");
    expect(() => parseArgs(["--bridge-pid", "1"])).toThrow("--app-server-bin");

    const call = { type: "mcpToolCall", server: "probe", tool: "echo", status: "completed" };
    const summary = (item: Record<string, unknown>) => summarizeItems([
      { type: "agentMessage", text: "I used probe/echo" },
      { type: "commandExecution", exitCode: 0, status: "completed" },
      item,
    ]);
    const run = (live: typeof call, reloaded: typeof call) => evaluateSmokeReport(
      {
        socketOrUrl: "/tmp/test.sock",
        binaries: [],
        live: { ...summary(live), reasoningSummaryDeltas: 0, reasoningTextDeltas: 0, turnStatus: "completed" },
        reloaded: { ...summary(reloaded), source: "thread/items/list" },
        rollout: { exists: true, lineCount: 6 },
      },
      { requireReasoning: false, requireTool: true, checkRollout: true, expectMcp: opts.expectMcp },
    );
    expect(run(call, call).ok).toBe(true);
    for (const bad of [
      { ...call, status: "failed" },
      { ...call, error: { message: "denied" } },
      { ...call, tool: "other" },
      { ...call, server: "other" },
    ]) {
      expect(run(bad, call).failures).toEqual(["missing successful probe/echo MCP call in live transcript"]);
      expect(run(call, bad).failures).toEqual(["missing successful probe/echo MCP call in reloaded transcript"]);
    }
  });

  test("evaluateSmokeReport rejects declined or nonzero-exit command executions", () => {
    const declined = summarizeItems([
      { type: "reasoning", id: "r1", summary: ["Trying command"], content: [] },
      { type: "commandExecution", id: "c1", command: "echo PREVIEW_SMOKE_FAIL", status: "declined", exitCode: null },
      { type: "commandExecution", id: "c2", command: "false", status: "completed", exitCode: 1 },
      { type: "agentMessage", id: "a1", text: "PREVIEW_SMOKE_FAIL" },
    ]);
    expect(declined.toolItems).toBe(0);
    expect(declined.failedToolItems).toBe(2);
    const report = evaluateSmokeReport(
      {
        threadId: "thr-declined",
        turnId: "turn-declined",
        nonce: "PREVIEW_SMOKE_FAIL",
        socketOrUrl: "/tmp/test.sock",
        binaries: [],
        live: { ...declined, reasoningSummaryDeltas: 1, reasoningTextDeltas: 0, turnStatus: "completed" },
        reloaded: { ...declined, source: "thread/items/list" },
        rollout: { path: "/tmp/rollout-thr-declined.jsonl", exists: true, lineCount: 6 },
      },
      { requireReasoning: true, requireTool: true, checkRollout: true },
    );
    expect(report.ok).toBe(false);
    expect(report.failures.some((f) => f.includes("declined/failed"))).toBe(true);
  });

  test("evaluateSmokeReport passes when live and reloaded transcripts preserve reasoning, tools, and nonce", () => {
    const items = [
      { type: "reasoning", id: "r1", summary: ["Checking file"], content: [] },
      { type: "commandExecution", id: "c1", command: "echo PREVIEW_SMOKE_ABCD" },
      { type: "agentMessage", id: "a1", text: "PREVIEW_SMOKE_ABCD" },
    ];
    const summary = summarizeItems(items);
    const report = evaluateSmokeReport(
      {
        threadId: "thr-1",
        turnId: "turn-1",
        nonce: "PREVIEW_SMOKE_ABCD",
        socketOrUrl: "/tmp/test.sock",
        provider: "gemini-web",
        binaries: [],
        live: { ...summary, reasoningSummaryDeltas: 1, reasoningTextDeltas: 0, turnStatus: "completed" },
        reloaded: { ...summary, source: "thread/items/list" },
        rollout: { path: "/tmp/rollout-thr-1.jsonl", exists: true, lineCount: 12 },
      },
      { requireReasoning: true, requireTool: true, checkRollout: true },
    );
    expect(report.ok).toBe(true);
    expect(report.failures).toEqual([]);
  });

  test("evaluateSmokeReport catches content-only reasoning and reload drops", () => {
    const live = summarizeItems([
      { type: "reasoning", id: "r1", summary: [], content: ["hidden thought"] },
      { type: "commandExecution", id: "c1", command: "echo PREVIEW_SMOKE_1234" },
      { type: "agentMessage", id: "a1", text: "PREVIEW_SMOKE_1234" },
    ]);
    const reloaded = summarizeItems([
      { type: "agentMessage", id: "a1", text: "PREVIEW_SMOKE_1234" },
    ]);
    const report = evaluateSmokeReport(
      {
        threadId: "thr-2",
        turnId: "turn-2",
        nonce: "PREVIEW_SMOKE_1234",
        socketOrUrl: "/tmp/test.sock",
        provider: "gemini-web",
        binaries: [],
        live: {
          ...live,
          reasoningSummaryDeltas: 0,
          reasoningTextDeltas: 2,
          turnStatus: "failed",
          turnError: "runner exited 1",
        },
        reloaded: { ...reloaded, source: "thread/read" },
        rollout: { exists: false, lineCount: 0 },
      },
      { requireReasoning: true, requireTool: true, checkRollout: true },
    );
    expect(report.ok).toBe(false);
    expect(report.failures.some((f) => f.includes("empty summary"))).toBe(true);
    expect(report.failures.some((f) => f.includes("after reload"))).toBe(true);
    expect(report.failures.some((f) => f.includes("rollout-*.jsonl"))).toBe(true);
    expect(report.failures.some((f) => f.includes("runner exited 1"))).toBe(true);
  });

  test("extractListedItems unwraps ThreadItemEntry wrappers from thread/items/list", () => {
    const items = extractListedItems([
      { turnId: "t1", item: { type: "reasoning", id: "r1", summary: ["Plan"], content: [] } },
      { turnId: "t1", item: { type: "commandExecution", id: "c1", command: "pwd" } },
      { turnId: "t1", item: { type: "agentMessage", id: "a1", text: "done" } },
    ]);
    const summary = summarizeItems(items);
    expect(summary.reasoningSummaryCount).toBe(1);
    expect(summary.toolItems).toBe(1);
    expect(summary.agentText).toBe("done");
  });

  test("evaluateSmokeReport supports custom prompts without random nonce", () => {
    const items = [
      { type: "reasoning", id: "r1", summary: ["Thinking"], content: [] },
      { type: "commandExecution", id: "c1", command: "pwd" },
      { type: "agentMessage", id: "a1", text: "/tmp/repo" },
    ];
    const summary = summarizeItems(items);
    const report = evaluateSmokeReport(
      {
        threadId: "thr-custom",
        turnId: "turn-custom",
        nonce: undefined,
        socketOrUrl: "/tmp/test.sock",
        provider: "gemini-web",
        binaries: [],
        live: { ...summary, reasoningSummaryDeltas: 1, reasoningTextDeltas: 0, turnStatus: "completed" },
        reloaded: { ...summary, source: "thread/items/list" },
        rollout: { path: "/tmp/rollout-thr-custom.jsonl", exists: true, lineCount: 6 },
      },
      { requireReasoning: true, requireTool: true, checkRollout: true },
    );
    expect(report.ok).toBe(true);
  });

  test("parseArgs applies defaults, flags, and app-server-control CODEX_HOME inference", () => {
    const opts = parseArgs([
      "--socket",
      "/tmp/custom/app-server-control/app-server-control.sock",
      "--provider",
      "gemini-web",
      "--timeout-sec",
      "45",
      "--keep-thread",
      "--json",
    ]);
    expect(opts.socket).toBe("/tmp/custom/app-server-control/app-server-control.sock");
    expect(opts.codexHome).toBe("/tmp/custom");
    expect(opts.timeoutSec).toBe(45);
    expect(opts.keepThread).toBe(true);
    expect(opts.json).toBe(true);

    const flatOpts = parseArgs(["--socket", "/tmp/preview/app-server-control.sock"]);
    expect(flatOpts.codexHome).toBe("/tmp/preview");
    expect(flatOpts.provider).toBeUndefined();
  });
});
