#!/usr/bin/env bun
/**
 * Real-turn Gemini preview smoke test.
 *
 * Drives a running mekugi-app-server (over its Unix control socket or a WS URL)
 * with a real non-mocked turn that exercises reasoning and tool execution, then
 * checks binary hashes (when provided), live streaming, thread reload parity,
 * and rollout persistence on disk.
 */

import { createHash, randomBytes } from "node:crypto";
import { existsSync, readdirSync, readFileSync, realpathSync, statSync } from "node:fs";
import net from "node:net";
import { basename, dirname, join, resolve } from "node:path";
import { subprotocol } from "../mekugi-webui/app/src/lib/protocol";

export const TOOL_ITEM_TYPES = new Set([
  "commandExecution",
  "fileChange",
  "mcpToolCall",
  "dynamicToolCall",
  "webSearch",
]);

export interface SmokeOptions {
  socket?: string;
  url?: string;
  tokenFile?: string;
  subprotocol?: string;
  provider?: string;
  model?: string;
  cwd: string;
  prompt?: string;
  codexHome?: string;
  appServerBin?: string;
  appServerPid?: number;
  bridgePid?: number;
  expectMcp?: string;
  timeoutSec: number;
  keepThread: boolean;
  json: boolean;
  requireReasoning: boolean;
  requireTool: boolean;
}

export interface BinaryHashResult {
  name: string;
  expectedPath: string;
  expectedSha256: string;
  runningPid?: number;
  runningPath?: string;
  runningSha256?: string;
  ok: boolean;
  error?: string;
}

export interface TranscriptSummary {
  reasoningItems: number;
  reasoningSummaryCount: number;
  reasoningContentOnlyCount: number;
  toolItems: number;
  failedToolItems: number;
  toolTypes: string[];
  mcpCalls: string[];
  agentMessages: number;
  agentText: string;
}

export interface SmokeReport {
  ok: boolean;
  threadId?: string;
  turnId?: string;
  nonce?: string;
  socketOrUrl: string;
  provider?: string;
  model?: string;
  binaries: BinaryHashResult[];
  live: TranscriptSummary & {
    reasoningSummaryDeltas: number;
    reasoningTextDeltas: number;
    turnStatus?: string;
    turnError?: string;
  };
  reloaded: TranscriptSummary & {
    source: "thread/items/list" | "thread/read" | "none";
  };
  rollout: {
    path?: string;
    exists: boolean;
    lineCount: number;
  };
  failures: string[];
}

export function parseArgs(argv: string[]): SmokeOptions {
  const opts: SmokeOptions = {
    socket: process.env.MEKUGI_PREVIEW_SOCKET || "/tmp/mekugi-gemini-preview/app-server-control.sock",
    cwd: process.cwd(),
    timeoutSec: 120,
    keepThread: false,
    json: false,
    requireReasoning: true,
    requireTool: true,
  };
  let explicitSocket = false;
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const next = (): string => {
      if (i + 1 >= argv.length) throw new Error(`missing value for ${arg}`);
      return argv[++i];
    };
    switch (arg) {
      case "--help":
      case "-h":
        printHelp();
        process.exit(0);
      case "--socket":
        opts.socket = next();
        explicitSocket = true;
        break;
      case "--url":
        opts.url = next();
        if (!explicitSocket) opts.socket = undefined;
        break;
      case "--token-file":
        opts.tokenFile = next();
        break;
      case "--subprotocol":
        opts.subprotocol = next();
        break;
      case "--provider":
        opts.provider = next();
        break;
      case "--model":
        opts.model = next();
        break;
      case "--cwd":
        opts.cwd = resolve(next());
        break;
      case "--prompt":
        opts.prompt = next();
        break;
      case "--codex-home":
        opts.codexHome = resolve(next());
        break;
      case "--app-server-bin":
        opts.appServerBin = resolve(next());
        break;
      case "--app-server-pid": {
        const pid = Number(next());
        if (!Number.isInteger(pid) || pid <= 0) throw new Error("--app-server-pid must be a positive integer");
        opts.appServerPid = pid;
        break;
      }
      case "--bridge-pid": {
        const pid = Number(next());
        if (!Number.isInteger(pid) || pid <= 0) throw new Error("--bridge-pid must be a positive integer");
        opts.bridgePid = pid;
        break;
      }
      case "--expect-mcp":
        opts.expectMcp = next();
        if (!/^[^/\s]+\/[^/\s]+$/.test(opts.expectMcp)) {
          throw new Error("--expect-mcp requires SERVER/TOOL");
        }
        break;
      case "--timeout-sec": {
        const parsed = Number(next());
        if (!Number.isFinite(parsed) || parsed <= 0) {
          throw new Error("--timeout-sec must be a positive number");
        }
        opts.timeoutSec = parsed;
        break;
      }
      case "--keep-thread":
        opts.keepThread = true;
        break;
      case "--no-require-reasoning":
        opts.requireReasoning = false;
        break;
      case "--no-require-tool":
        opts.requireTool = false;
        break;
      case "--json":
        opts.json = true;
        break;
      default:
        throw new Error(`unknown argument: ${arg}`);
    }
  }
  if (opts.bridgePid && !opts.appServerBin) {
    throw new Error("--bridge-pid requires --app-server-bin");
  }
  if (opts.expectMcp && !opts.prompt) {
    throw new Error("--expect-mcp requires a --prompt asking for that tool");
  }
  if (!opts.codexHome && opts.socket) {
    const parent = dirname(resolve(opts.socket));
    opts.codexHome = basename(parent) === "app-server-control" ? dirname(parent) : parent;
  }
  return opts;
}

function printHelp(): void {
  console.log(
    [
      "Usage: bun scripts/preview-gemini-smoke.ts [options]",
      "",
      "Options:",
      "  --socket <path>         Control Unix socket (default: $MEKUGI_PREVIEW_SOCKET or /tmp/mekugi-gemini-preview/app-server-control.sock)",
      "  --url <ws-url>          WebSocket URL instead of Unix socket",
      "  --token-file <path>     Bearer token file for --url",
      "  --subprotocol <name>    WebSocket subprotocol for --url",
      "  --provider <id>         Model provider ID override (e.g. gemini-web; omitted uses server default)",
      "  --model <id>            Model ID override",
      "  --cwd <dir>             Thread working directory (default: cwd)",
      "  --prompt <text>         Custom fixed prompt (default: randomly generated nonce + read-only command)",
      "  --codex-home <dir>      CODEX_HOME for rollout checks (inferred from --socket; skipped in --url mode unless set)",
      "  --app-server-bin <path> Check server hash (and turn bridge for Gemini tool checks)",
      "  --app-server-pid <pid>  Explicit target app-server PID (required with --app-server-bin in --url mode)",
      "  --bridge-pid <pid>      Select the turn bridge if multiple are running",
      "  --expect-mcp SERVER/TOOL  Require --prompt to exercise this configured MCP live and on reload",
      "  --timeout-sec <sec>     Turn completion timeout in seconds (default: 120)",
      "  --keep-thread           Do not delete the smoke thread after verification",
      "  --no-require-reasoning  Allow turns without reasoning summaries",
      "  --no-require-tool       Allow turns without tool items",
      "  --json                  Emit JSON summary to stdout",
    ].join("\n"),
  );
}

export function sha256File(filePath: string): string {
  const hash = createHash("sha256");
  hash.update(readFileSync(filePath));
  return hash.digest("hex");
}

export type ProcessLookup =
  | { kind: "found"; pid: number; exePath: string }
  | { kind: "missing"; reason: string }
  | { kind: "ambiguous"; pids: number[]; reason: string };

export function lookupProcessByPid(pid: number): ProcessLookup {
  const exePath = `/proc/${pid}/exe`;
  try {
    statSync(exePath);
    return { kind: "found", pid, exePath };
  } catch {
    return { kind: "missing", reason: `process pid ${pid} is not running or unreadable` };
  }
}

export function matchesProcessArgv(
  argv: string[],
  expectedExeName: string,
  requiredArgSubstrings: string[] = [],
): boolean {
  if (argv.length === 0 || !argv[0]) return false;
  if (basename(argv[0]) !== expectedExeName) return false;
  if (requiredArgSubstrings.length === 0) return true;
  const args = argv.slice(1);
  return requiredArgSubstrings.some((needle) => args.some((a) => a.includes(needle)));
}

export function findUniqueProcessExe(
  label: string,
  match: (argv: string[], pid: number) => boolean,
): ProcessLookup {
  if (!existsSync("/proc")) {
    return { kind: "missing", reason: `/proc unavailable to inspect ${label}` };
  }
  const matches: Array<{ pid: number; exePath: string }> = [];
  for (const entry of readdirSync("/proc")) {
    if (!/^\d+$/.test(entry)) continue;
    const pid = Number(entry);
    if (pid === process.pid || pid === process.ppid) continue;
    try {
      const raw = readFileSync(`/proc/${pid}/cmdline`, "utf8");
      const argv = raw.split("\0").filter((part) => part.length > 0);
      if (argv.length === 0 || !match(argv, pid)) continue;
      const exePath = `/proc/${pid}/exe`;
      statSync(exePath);
      matches.push({ pid, exePath });
    } catch {
      // Process exited or unreadable.
    }
  }
  if (matches.length === 0) {
    return { kind: "missing", reason: `no running ${label} process found` };
  }
  if (matches.length > 1) {
    const pids = matches.map((m) => m.pid);
    return {
      kind: "ambiguous",
      pids,
      reason: `multiple ${label} processes matched (pids: ${pids.join(", ")}); specify an explicit PID flag`,
    };
  }
  return { kind: "found", ...matches[0] };
}

export function readSocketPidFile(socketPath: string): number | undefined {
  const pidFile = `${socketPath}.pid`;
  if (!existsSync(pidFile)) return undefined;
  try {
    const raw = readFileSync(pidFile, "utf8").trim();
    if (!raw) return undefined;
    if (/^\d+$/.test(raw)) return Number(raw);
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    return typeof parsed.pid === "number" && Number.isInteger(parsed.pid) && parsed.pid > 0
      ? parsed.pid
      : undefined;
  } catch {
    return undefined;
  }
}

export function resolveAppServerProcess(opts: {
  socket?: string;
  url?: string;
  appServerPid?: number;
}): ProcessLookup {
  if (opts.appServerPid !== undefined) {
    return lookupProcessByPid(opts.appServerPid);
  }
  if (opts.url) {
    return {
      kind: "missing",
      reason: "cannot attest mekugi-app-server binary in --url mode without --app-server-pid <pid>",
    };
  }
  if (!opts.socket) {
    return { kind: "missing", reason: "no socket or --app-server-pid provided for mekugi-app-server" };
  }
  const absSocket = resolve(opts.socket);
  const byCmd = findUniqueProcessExe(
    `mekugi-app-server for ${absSocket}`,
    (argv) => matchesProcessArgv(argv, "mekugi-app-server", [absSocket, opts.socket!]),
  );
  if (byCmd.kind === "found" || byCmd.kind === "ambiguous") return byCmd;
  const pidFromFile = readSocketPidFile(absSocket);
  if (pidFromFile !== undefined) {
    return lookupProcessByPid(pidFromFile);
  }
  return {
    kind: "missing",
    reason: `no mekugi-app-server process matched socket ${absSocket} (pass --app-server-pid <pid>)`,
  };
}

export function isTurnBridge(argv: string[]): boolean {
  return matchesProcessArgv(argv, "mekugi-app-server") &&
    argv.slice(1).some((arg) => arg === "--turn-bridge-listen" || arg.startsWith("--turn-bridge-listen="));
}

export function verifyBinaryHash(
  name: string,
  expectedPath: string,
  lookup?: ProcessLookup | { pid: number; exePath: string },
): BinaryHashResult {
  if (!existsSync(expectedPath)) {
    return {
      name,
      expectedPath,
      expectedSha256: "",
      ok: false,
      error: `expected ${name} binary does not exist: ${expectedPath}`,
    };
  }
  const expectedSha256 = sha256File(expectedPath);
  if (!lookup) {
    return {
      name,
      expectedPath,
      expectedSha256,
      ok: false,
      error: `no running ${name} process found`,
    };
  }
  if ("kind" in lookup && lookup.kind !== "found") {
    return {
      name,
      expectedPath,
      expectedSha256,
      ok: false,
      error: lookup.reason,
    };
  }
  const running = { pid: lookup.pid, exePath: lookup.exePath };
  try {
    const runningSha256 = sha256File(running.exePath);
    let resolvedExe = running.exePath;
    try {
      resolvedExe = realpathSync(running.exePath);
    } catch {
      // Deleted unlinked binary keeps /proc/<pid>/exe path.
    }
    const ok = runningSha256 === expectedSha256;
    return {
      name,
      expectedPath,
      expectedSha256,
      runningPid: running.pid,
      runningPath: resolvedExe,
      runningSha256,
      ok,
      error: ok
        ? undefined
        : `${name} pid ${running.pid} binary hash mismatch (running ${runningSha256.slice(0, 12)} != expected ${expectedSha256.slice(0, 12)})`,
    };
  } catch (err) {
    return {
      name,
      expectedPath,
      expectedSha256,
      runningPid: running.pid,
      runningPath: running.exePath,
      ok: false,
      error: `failed to hash running ${name} pid ${running.pid}: ${String(err)}`,
    };
  }
}

export function extractListedItems(entries: unknown[]): Array<Record<string, unknown>> {
  const out: Array<Record<string, unknown>> = [];
  for (const raw of entries) {
    if (!raw || typeof raw !== "object") continue;
    const entry = raw as Record<string, unknown>;
    if (entry.item && typeof entry.item === "object" && !Array.isArray(entry.item)) {
      out.push(entry.item as Record<string, unknown>);
    } else {
      out.push(entry);
    }
  }
  return out;
}

function isSucceededToolItem(type: string, item: Record<string, unknown>): boolean {
  const status = typeof item.status === "string" ? item.status : undefined;
  if (type === "commandExecution") {
    if (status && status !== "completed") return false;
    if (typeof item.exitCode === "number" && item.exitCode !== 0) return false;
    return true;
  }
  if (type === "fileChange") {
    return !status || status === "completed";
  }
  if (type === "mcpToolCall") {
    return (!status || status === "completed") && !item.error;
  }
  if (type === "dynamicToolCall") {
    return (!status || status === "completed") && item.success !== false;
  }
  return true;
}

export function summarizeItems(items: Array<Record<string, unknown>>): TranscriptSummary {
  let reasoningItems = 0;
  let reasoningSummaryCount = 0;
  let reasoningContentOnlyCount = 0;
  let toolItems = 0;
  let failedToolItems = 0;
  const toolTypes: string[] = [];
  const mcpCalls: string[] = [];
  let agentMessages = 0;
  const agentTexts: string[] = [];

  for (const item of items) {
    const type = typeof item.type === "string" ? item.type : "";
    if (type === "reasoning") {
      reasoningItems++;
      const summary = Array.isArray(item.summary)
        ? item.summary.filter((s) => typeof s === "string" && s.trim().length > 0)
        : [];
      const content = Array.isArray(item.content)
        ? item.content.filter((s) => typeof s === "string" && s.trim().length > 0)
        : [];
      if (summary.length > 0) reasoningSummaryCount++;
      else if (content.length > 0) reasoningContentOnlyCount++;
    } else if (TOOL_ITEM_TYPES.has(type)) {
      if (isSucceededToolItem(type, item)) {
        toolItems++;
        if (!toolTypes.includes(type)) toolTypes.push(type);
        if (type === "mcpToolCall" && item.status === "completed" &&
            typeof item.server === "string" && typeof item.tool === "string") {
          mcpCalls.push(`${item.server}/${item.tool}`);
        }
      } else {
        failedToolItems++;
      }
    } else if (type === "agentMessage") {
      agentMessages++;
      if (typeof item.text === "string" && item.text.trim()) {
        agentTexts.push(item.text);
      }
    }
  }

  return {
    reasoningItems,
    reasoningSummaryCount,
    reasoningContentOnlyCount,
    toolItems,
    failedToolItems,
    toolTypes,
    mcpCalls,
    agentMessages,
    agentText: agentTexts.join("\n"),
  };
}

export function evaluateSmokeReport(
  report: Omit<SmokeReport, "ok" | "failures">,
  requirements: { requireReasoning: boolean; requireTool: boolean; checkRollout: boolean; expectMcp?: string },
): SmokeReport {
  const failures: string[] = [];

  for (const bin of report.binaries) {
    if (!bin.ok) {
      failures.push(bin.error || `${bin.name} binary hash verification failed`);
    }
  }

  if (report.live.turnStatus && report.live.turnStatus !== "completed") {
    const detail = report.live.turnError ? `: ${report.live.turnError}` : "";
    failures.push(
      `turn finished with status "${report.live.turnStatus}" instead of "completed"${detail}`,
    );
  }

  if (report.nonce) {
    if (!report.live.agentText.includes(report.nonce)) {
      failures.push(`live assistant message did not include smoke nonce "${report.nonce}"`);
    }
    if (!report.reloaded.agentText.includes(report.nonce)) {
      failures.push(`reloaded transcript (${report.reloaded.source}) did not include smoke nonce "${report.nonce}"`);
    }
  } else {
    if (!report.live.agentText.trim()) {
      failures.push("missing live assistant message text");
    }
    if (!report.reloaded.agentText.trim()) {
      failures.push(`missing reloaded assistant message text (${report.reloaded.source})`);
    }
  }

  if (requirements.requireReasoning) {
    if (report.live.reasoningSummaryCount === 0 && report.live.reasoningSummaryDeltas === 0) {
      if (report.live.reasoningContentOnlyCount > 0 || report.live.reasoningTextDeltas > 0) {
        failures.push(
          "live reasoning only populated item.content/textDelta with empty summary (WebUI renders item.summary)",
        );
      } else {
        failures.push("missing live reasoning summary items/deltas");
      }
    }
    if (report.reloaded.reasoningSummaryCount === 0) {
      if (report.reloaded.reasoningContentOnlyCount > 0) {
        failures.push(
          `reloaded reasoning (${report.reloaded.source}) only had content with empty summary`,
        );
      } else {
        failures.push(`missing reasoning summary items after reload (${report.reloaded.source})`);
      }
    }
  }

  if (requirements.requireTool) {
    if (report.live.toolItems === 0) {
      failures.push(
        report.live.failedToolItems > 0
          ? `no succeeded live tool items (${report.live.failedToolItems} declined/failed)`
          : "missing live tool/command execution items",
      );
    }
    if (report.reloaded.toolItems === 0) {
      failures.push(
        report.reloaded.failedToolItems > 0
          ? `no succeeded tool items after reload (${report.reloaded.source}; ${report.reloaded.failedToolItems} declined/failed)`
          : `missing tool/command execution items after reload (${report.reloaded.source})`,
      );
    }
  }

  if (requirements.expectMcp) {
    for (const source of ["live", "reloaded"] as const) {
      if (!report[source].mcpCalls.includes(requirements.expectMcp)) {
        failures.push(`missing successful ${requirements.expectMcp} MCP call in ${source} transcript`);
      }
    }
  }

  if (requirements.checkRollout) {
    if (!report.rollout.exists) {
      failures.push(`persisted rollout-*.jsonl not found for thread ${report.threadId ?? "<unknown>"}`);
    } else if (report.rollout.lineCount === 0) {
      failures.push(`persisted rollout file is empty: ${report.rollout.path}`);
    }
  }

  return {
    ...report,
    ok: failures.length === 0,
    failures,
  };
}

export function findRolloutFile(codexHome: string | undefined, threadId: string): string | undefined {
  if (!codexHome) return undefined;
  const sessionsDir = join(codexHome, "sessions");
  if (!existsSync(sessionsDir)) return undefined;
  const stack = [sessionsDir];
  while (stack.length > 0) {
    const dir = stack.pop()!;
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) {
        stack.push(full);
      } else if (
        entry.isFile() &&
        entry.name.startsWith("rollout-") &&
        entry.name.endsWith(`${threadId}.jsonl`)
      ) {
        return full;
      }
    }
  }
  return undefined;
}

/**
 * Minimal RFC 6455 WebSocket client over a Unix domain socket.
 * Supports client masking, 7/16/64-bit payload lengths, fragmented text frames,
 * and automatic pong responses.
 */
export class UnixWebSocket {
  private socket: net.Socket;
  private buffer = Buffer.alloc(0);
  private upgraded = false;
  private expectedAccept = "";
  private fragmentedOpcode = 0;
  private fragments: Buffer[] = [];
  private closed = false;
  public onmessage?: (data: string) => void;
  public onclose?: (code: number, reason: string) => void;
  public onerror?: (err: Error) => void;

  private constructor(socket: net.Socket) {
    this.socket = socket;
  }

  static connect(socketPath: string, path = "/rpc"): Promise<UnixWebSocket> {
    return new Promise((resolvePromise, rejectPromise) => {
      const sock = net.connect(socketPath);
      const client = new UnixWebSocket(sock);
      const key = randomBytes(16).toString("base64");
      client.expectedAccept = createHash("sha1")
        .update(key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")
        .digest("base64");

      let settled = false;
      const fail = (err: Error) => {
        if (!settled) {
          settled = true;
          sock.destroy();
          rejectPromise(err);
        } else {
          client.onerror?.(err);
        }
      };

      sock.on("error", fail);
      sock.on("close", () => {
        if (!settled) {
          settled = true;
          rejectPromise(new Error("socket closed before WebSocket handshake completed"));
          return;
        }
        if (!client.closed) {
          client.closed = true;
          client.onclose?.(1006, "");
        }
      });

      sock.on("connect", () => {
        sock.write(
          [
            `GET ${path} HTTP/1.1`,
            "Host: localhost",
            "Upgrade: websocket",
            "Connection: Upgrade",
            `Sec-WebSocket-Key: ${key}`,
            "Sec-WebSocket-Version: 13",
            "",
            "",
          ].join("\r\n"),
        );
      });

      sock.on("data", (chunk: Buffer) => {
        client.buffer = client.buffer.length === 0 ? chunk : Buffer.concat([client.buffer, chunk]);
        if (!client.upgraded) {
          const headerEnd = client.buffer.indexOf("\r\n\r\n");
          if (headerEnd === -1) return;
          const headerText = client.buffer.subarray(0, headerEnd).toString("utf8");
          client.buffer = client.buffer.subarray(headerEnd + 4);
          const lines = headerText.split("\r\n");
          if (!lines[0]?.includes(" 101 ")) {
            fail(new Error(`WebSocket upgrade rejected: ${lines[0] ?? "empty response"}`));
            return;
          }
          const acceptLine = lines.find((l) => l.toLowerCase().startsWith("sec-websocket-accept:"));
          const acceptVal = acceptLine?.split(":").slice(1).join(":").trim();
          if (acceptVal !== client.expectedAccept) {
            fail(new Error("WebSocket upgrade returned mismatched Sec-WebSocket-Accept"));
            return;
          }
          client.upgraded = true;
          settled = true;
          resolvePromise(client);
        }
        client.drainFrames();
      });
    });
  }

  private drainFrames(): void {
    while (this.buffer.length >= 2) {
      const b0 = this.buffer[0];
      const b1 = this.buffer[1];
      const fin = (b0 & 0x80) !== 0;
      const opcode = b0 & 0x0f;
      const masked = (b1 & 0x80) !== 0;
      let payloadLen = b1 & 0x7f;
      let offset = 2;

      if (payloadLen === 126) {
        if (this.buffer.length < 4) return;
        payloadLen = this.buffer.readUInt16BE(2);
        offset = 4;
      } else if (payloadLen === 127) {
        if (this.buffer.length < 10) return;
        const bigLen = this.buffer.readBigUInt64BE(2);
        if (bigLen > BigInt(64 * 1024 * 1024)) {
          this.onerror?.(new Error(`WebSocket frame too large: ${bigLen}`));
          this.close();
          return;
        }
        payloadLen = Number(bigLen);
        offset = 10;
      }

      const maskLen = masked ? 4 : 0;
      if (this.buffer.length < offset + maskLen + payloadLen) return;

      const slice = this.buffer.subarray(offset + maskLen, offset + maskLen + payloadLen);
      let payload: Buffer = slice;
      if (masked) {
        payload = Buffer.from(slice);
        const mask = this.buffer.subarray(offset, offset + 4);
        for (let i = 0; i < payload.length; i++) {
          payload[i] ^= mask[i & 3];
        }
      }
      this.buffer = this.buffer.subarray(offset + maskLen + payloadLen);

      if (opcode === 0x9) {
        this.sendFrame(0xa, payload);
        continue;
      }
      if (opcode === 0xa) {
        continue;
      }
      if (opcode === 0x8) {
        const code = payload.length >= 2 ? payload.readUInt16BE(0) : 1000;
        const reason = payload.length > 2 ? payload.subarray(2).toString("utf8") : "";
        this.closed = true;
        this.socket.end();
        this.onclose?.(code, reason);
        return;
      }
      if (opcode === 0x1 || opcode === 0x2) {
        if (fin) {
          this.onmessage?.(payload.toString("utf8"));
        } else {
          this.fragmentedOpcode = opcode;
          this.fragments = [Buffer.from(payload)];
        }
      } else if (opcode === 0x0 && this.fragmentedOpcode !== 0) {
        this.fragments.push(Buffer.from(payload));
        if (fin) {
          const joined = Buffer.concat(this.fragments);
          this.fragmentedOpcode = 0;
          this.fragments = [];
          this.onmessage?.(joined.toString("utf8"));
        }
      }
    }
  }

  private sendFrame(opcode: number, payload: Buffer): void {
    const mask = randomBytes(4);
    let header: Buffer;
    if (payload.length < 126) {
      header = Buffer.alloc(6);
      header[0] = 0x80 | opcode;
      header[1] = 0x80 | payload.length;
      mask.copy(header, 2);
    } else if (payload.length < 65536) {
      header = Buffer.alloc(8);
      header[0] = 0x80 | opcode;
      header[1] = 0x80 | 126;
      header.writeUInt16BE(payload.length, 2);
      mask.copy(header, 4);
    } else {
      header = Buffer.alloc(14);
      header[0] = 0x80 | opcode;
      header[1] = 0x80 | 127;
      header.writeBigUInt64BE(BigInt(payload.length), 2);
      mask.copy(header, 10);
    }
    const masked = Buffer.allocUnsafe(payload.length);
    for (let i = 0; i < payload.length; i++) {
      masked[i] = payload[i] ^ mask[i & 3];
    }
    this.socket.write(Buffer.concat([header, masked]));
  }

  send(text: string): void {
    this.sendFrame(0x1, Buffer.from(text, "utf8"));
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    try {
      this.sendFrame(0x8, Buffer.alloc(0));
    } catch {
      // Ignore write-after-close.
    }
    this.socket.end();
  }
}

interface Transport {
  send(text: string): void;
  close(): void;
  onmessage?: (data: string) => void;
  onclose?: (code: number, reason: string) => void;
  onerror?: (err: Error) => void;
}

function viaConnector(opts: SmokeOptions): boolean {
  return !!opts.url && new URL(opts.url).pathname.endsWith("/api/control");
}

async function openTransport(opts: SmokeOptions): Promise<Transport> {
  if (opts.url) {
    const headers: Record<string, string> = {};
    if (opts.tokenFile && !viaConnector(opts)) {
      headers.Authorization = `Bearer ${readFileSync(opts.tokenFile, "utf8").trim()}`;
    }
    const wsOpts: Record<string, unknown> = { headers };
    if (opts.subprotocol) wsOpts.protocols = [opts.subprotocol];
    return await new Promise<Transport>((resolvePromise, rejectPromise) => {
      const ws = viaConnector(opts)
        ? new WebSocket(opts.url!, opts.subprotocol ?? subprotocol)
        : new WebSocket(opts.url!, wsOpts as unknown as string[]);
      let settled = false;
      const transport: Transport = {
        send: (text) => ws.send(text),
        close: () => ws.close(),
      };
      ws.onopen = () => {
        settled = true;
        resolvePromise(transport);
      };
      ws.onmessage = (ev) => transport.onmessage?.(String(ev.data));
      ws.onclose = (ev) => {
        if (!settled) {
          settled = true;
          rejectPromise(new Error(`WebSocket closed before open (${ev.code} ${ev.reason})`));
        } else {
          transport.onclose?.(ev.code, ev.reason);
        }
      };
      ws.onerror = () => {
        const err = new Error(`WebSocket connection error for ${opts.url}`);
        if (!settled) {
          settled = true;
          rejectPromise(err);
        } else {
          transport.onerror?.(err);
        }
      };
    });
  }
  if (!opts.socket) {
    throw new Error("either --socket or --url is required");
  }
  return await UnixWebSocket.connect(opts.socket, "/rpc");
}

export class AppServerRpcClient {
  private nextId = 1;
  private pending = new Map<
    number,
    { resolve: (val: Record<string, unknown>) => void; reject: (err: Error) => void }
  >();
  private notificationListeners: Array<(method: string, params: Record<string, unknown>) => void> =
    [];

  constructor(private transport: Transport) {
    transport.onmessage = (raw) => this.handleMessage(raw);
    transport.onclose = (code, reason) => {
      const err = new Error(`RPC transport closed (${code}${reason ? ": " + reason : ""})`);
      for (const entry of this.pending.values()) entry.reject(err);
      this.pending.clear();
    };
    transport.onerror = (err) => {
      for (const entry of this.pending.values()) entry.reject(err);
      this.pending.clear();
    };
  }

  private handleMessage(raw: string): void {
    let msg: Record<string, unknown>;
    try {
      msg = JSON.parse(raw) as Record<string, unknown>;
    } catch {
      return;
    }
    if (typeof msg.id === "number" && this.pending.has(msg.id)) {
      const waiter = this.pending.get(msg.id)!;
      this.pending.delete(msg.id);
      if (msg.error && typeof msg.error === "object") {
        const e = msg.error as Record<string, unknown>;
        waiter.reject(new Error(`RPC error (${e.code ?? "?"}): ${e.message ?? JSON.stringify(e)}`));
      } else {
        waiter.resolve((msg.result as Record<string, unknown>) ?? {});
      }
      return;
    }
    if (typeof msg.method === "string") {
      const params = (msg.params as Record<string, unknown>) ?? {};
      for (const listener of this.notificationListeners) {
        listener(msg.method, params);
      }
    }
  }

  onNotification(listener: (method: string, params: Record<string, unknown>) => void): void {
    this.notificationListeners.push(listener);
  }

  request(
    method: string,
    params: Record<string, unknown>,
    timeoutMs = 30_000,
  ): Promise<Record<string, unknown>> {
    const id = this.nextId++;
    return new Promise((resolvePromise, rejectPromise) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        rejectPromise(new Error(`RPC request ${method} timed out after ${timeoutMs}ms`));
      }, timeoutMs);
      this.pending.set(id, {
        resolve: (val) => {
          clearTimeout(timer);
          resolvePromise(val);
        },
        reject: (err) => {
          clearTimeout(timer);
          rejectPromise(err);
        },
      });
      this.transport.send(JSON.stringify({ jsonrpc: "2.0", id, method, params }));
    });
  }

  notify(method: string, params: Record<string, unknown> = {}): void {
    this.transport.send(JSON.stringify({ jsonrpc: "2.0", method, params }));
  }

  close(): void {
    this.transport.close();
  }
}

async function runSmoke(opts: SmokeOptions): Promise<SmokeReport> {
  const nonce = opts.prompt
    ? undefined
    : `PREVIEW_SMOKE_${randomBytes(4).toString("hex").toUpperCase()}`;
  const binaries: BinaryHashResult[] = [];

  if (opts.appServerBin) {
    const running = resolveAppServerProcess(opts);
    binaries.push(verifyBinaryHash("mekugi-app-server", opts.appServerBin, running));
    if (opts.bridgePid || (opts.provider === "gemini-web" && (opts.requireTool || opts.expectMcp))) {
      const bridge = findUniqueProcessExe("turn bridge", (argv, pid) =>
        (opts.bridgePid === undefined || opts.bridgePid === pid) && isTurnBridge(argv),
      );
      binaries.push(verifyBinaryHash("turn bridge", opts.appServerBin, bridge));
    }
  }

  const transport = await openTransport(opts);
  const rpc = new AppServerRpcClient(transport);

  let threadId: string | undefined;
  let turnId: string | undefined;
  const liveCompletedItems: Array<Record<string, unknown>> = [];
  let reasoningSummaryDeltas = 0;
  let reasoningTextDeltas = 0;
  let turnStatus: string | undefined;
  let turnError: string | undefined;
  let turnTimeout: ReturnType<typeof setTimeout> | undefined;

  try {
    await rpc.request("initialize", {
      clientInfo: { name: "mekugi-preview-gemini-smoke", version: "0.1.0" },
      capabilities: { experimentalApi: true },
      ...(viaConnector(opts) && opts.tokenFile
        ? { token: readFileSync(opts.tokenFile, "utf8").trim() }
        : {}),
    });
    rpc.notify("initialized");

    const startParams: Record<string, unknown> = {
      cwd: opts.cwd,
      ephemeral: false,
    };
    if (opts.provider) startParams.modelProvider = opts.provider;
    if (opts.model) startParams.model = opts.model;
    const started = await rpc.request("thread/start", startParams);
    const thread = started.thread as Record<string, unknown> | undefined;
    if (!thread || typeof thread.id !== "string") {
      throw new Error(`thread/start did not return thread.id: ${JSON.stringify(started)}`);
    }
    threadId = thread.id;

    const turnDone = new Promise<void>((resolveDone, rejectDone) => {
      turnTimeout = setTimeout(() => {
        rejectDone(new Error(`turn did not complete within ${opts.timeoutSec}s`));
      }, opts.timeoutSec * 1000);

      rpc.onNotification((method, params) => {
        const notifThreadId = typeof params.threadId === "string" ? params.threadId : undefined;
        if (notifThreadId && notifThreadId !== threadId) return;

        if (method === "item/reasoning/summaryTextDelta") {
          if (typeof params.delta === "string" && params.delta.length > 0) {
            reasoningSummaryDeltas++;
          }
        } else if (method === "item/reasoning/textDelta") {
          if (typeof params.delta === "string" && params.delta.length > 0) {
            reasoningTextDeltas++;
          }
        } else if (method === "item/completed") {
          const item = params.item as Record<string, unknown> | undefined;
          if (item && typeof item === "object") {
            liveCompletedItems.push(item);
          }
        } else if (method === "error") {
          const errObj = params.error as Record<string, unknown> | undefined;
          const msg =
            (typeof errObj?.message === "string" && errObj.message) ||
            (typeof params.message === "string" && params.message) ||
            undefined;
          if (msg) turnError = msg;
        } else if (method === "turn/completed") {
          const turn = params.turn as Record<string, unknown> | undefined;
          turnStatus = typeof turn?.status === "string" ? turn.status : "completed";
          const errObj = turn?.error as Record<string, unknown> | undefined;
          if (typeof errObj?.message === "string" && errObj.message) {
            turnError = errObj.message;
          }
          clearTimeout(turnTimeout);
          resolveDone();
        }
      });
    });

    const promptText =
      opts.prompt ??
      `Use the Mekugi Connected App to run the shell command echo "${nonce}" in the selected project, then reply with ONLY that exact token.`;

    const turnResp = await rpc.request("turn/start", {
      threadId,
      input: [{ type: "text", text: promptText }],
    });
    const turn = turnResp.turn as Record<string, unknown> | undefined;
    if (turn && typeof turn.id === "string") {
      turnId = turn.id;
    }

    await turnDone;

    let reloadedItems: Array<Record<string, unknown>> = [];
    let reloadSource: "thread/items/list" | "thread/read" | "none" = "none";
    try {
      const itemsResp = await rpc.request("thread/items/list", { threadId, limit: 200 });
      const data = itemsResp.data;
      if (Array.isArray(data)) {
        reloadedItems = extractListedItems(data);
        reloadSource = "thread/items/list";
      }
    } catch {
      // Fall back to thread/read below.
    }
    if (reloadSource === "none") {
      const readResp = await rpc.request("thread/read", { threadId, includeTurns: true });
      const readThread = readResp.thread as Record<string, unknown> | undefined;
      const turns = Array.isArray(readThread?.turns)
        ? (readThread!.turns as Array<Record<string, unknown>>)
        : [];
      for (const t of turns) {
        if (Array.isArray(t.items)) {
          reloadedItems.push(...(t.items as Array<Record<string, unknown>>));
        }
      }
      reloadSource = "thread/read";
    }

    const rolloutPath = findRolloutFile(opts.codexHome, threadId);
    const rolloutExists = Boolean(rolloutPath && existsSync(rolloutPath));
    const rolloutLineCount =
      rolloutExists && rolloutPath
        ? readFileSync(rolloutPath, "utf8")
            .split("\n")
            .filter((l) => l.trim().length > 0).length
        : 0;

    const liveSummary = summarizeItems(liveCompletedItems);
    const reloadSummary = summarizeItems(reloadedItems);

    if (!opts.keepThread && threadId) {
      try {
        await rpc.request("thread/delete", { threadId }, 10_000);
      } catch {
        // Best-effort cleanup.
      }
    }

    return evaluateSmokeReport(
      {
        threadId,
        turnId,
        nonce,
        socketOrUrl: opts.url ?? opts.socket ?? "",
        provider: opts.provider,
        model: opts.model,
        binaries,
        live: {
          ...liveSummary,
          reasoningSummaryDeltas,
          reasoningTextDeltas,
          turnStatus,
          turnError,
        },
        reloaded: {
          ...reloadSummary,
          source: reloadSource,
        },
        rollout: {
          path: rolloutPath,
          exists: rolloutExists,
          lineCount: rolloutLineCount,
        },
      },
      {
        requireReasoning: opts.requireReasoning,
        requireTool: opts.requireTool,
        expectMcp: opts.expectMcp,
        checkRollout: Boolean(opts.codexHome),
      },
    );
  } finally {
    clearTimeout(turnTimeout);
    rpc.close();
  }
}

function printHumanReport(report: SmokeReport): void {
  const verdict = report.ok ? "PASS" : "FAIL";
  console.log(`Preview Gemini smoke: ${verdict}`);
  console.log(`  endpoint:  ${report.socketOrUrl}`);
  console.log(`  provider:  ${report.provider ?? "(server default)"}${report.model ? " (" + report.model + ")" : ""}`);
  console.log(`  thread:    ${report.threadId ?? "-"} (turn: ${report.turnId ?? "-"})`);
  console.log(`  nonce:     ${report.nonce ?? "(custom prompt)"}`);
  for (const b of report.binaries) {
    console.log(
      `  binary ${b.name}: ${b.ok ? "ok" : "FAIL"} (${b.runningSha256?.slice(0, 12) ?? "?"} vs ${b.expectedSha256.slice(0, 12)})`,
    );
  }
  console.log(
    `  live:      status=${report.live.turnStatus ?? "?"} reasoning_summary=${report.live.reasoningSummaryCount} (deltas=${report.live.reasoningSummaryDeltas}) tools=${report.live.toolItems} [${report.live.toolTypes.join(",")}] nonce=${report.nonce ? report.live.agentText.includes(report.nonce) : "n/a"}`,
  );
  console.log(
    `  reloaded:  source=${report.reloaded.source} reasoning_summary=${report.reloaded.reasoningSummaryCount} tools=${report.reloaded.toolItems} [${report.reloaded.toolTypes.join(",")}] nonce=${report.nonce ? report.reloaded.agentText.includes(report.nonce) : "n/a"}`,
  );
  console.log(
    `  rollout:   ${report.rollout.exists ? report.rollout.path + " (" + report.rollout.lineCount + " lines)" : "not found"}`,
  );
  if (report.live.mcpCalls.length || report.reloaded.mcpCalls.length) {
    console.log(`  MCP:       live=${report.live.mcpCalls.join(",")} reloaded=${report.reloaded.mcpCalls.join(",")}`);
  }
  if (report.failures.length > 0) {
    console.error("Failures:");
    for (const f of report.failures) {
      console.error(`  - ${f}`);
    }
  }
}

if (import.meta.main) {
  try {
    const opts = parseArgs(process.argv.slice(2));
    const report = await runSmoke(opts);
    if (opts.json) {
      console.log(JSON.stringify(report, null, 2));
    } else {
      printHumanReport(report);
    }
    process.exit(report.ok ? 0 : 1);
  } catch (err) {
    console.error(`preview-gemini-smoke error: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  }
}
