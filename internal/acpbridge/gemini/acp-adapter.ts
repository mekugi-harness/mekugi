import { createHash } from "node:crypto";
import { constants } from "node:fs";
import { appendFile, mkdir, open, readFile, realpath, stat, unlink } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, isAbsolute, join } from "node:path";
import { createInterface } from "node:readline";
import { GeminiSpeech } from "./gemini-speech";
import {
  MultiAccountCookieStore,
  SerialQueue,
  writeJsonFileAtomic,
  parseGoogleCookies,
  type CookieState,
} from "./gemini-cookies";
import {
  AUTO_CONTINUE_CONTEXT_TAG,
  AUTO_CONTINUE_MARKER,
  AUTO_CONTINUE_PROMPT,
  GeminiAuthError,
  GeminiWebClient,
  isAutoContinueTailPrefix,
  prependWorkspaceContext,
  isFreeGeminiAccount,
  stripAutoContinueMarker,
  type GeminiBootstrap,
  type GeminiConversationTool,
  type GeminiEndpoints,
  type GeminiMention,
  type GeminiModel,
  type GeminiUploadedAttachment,
  type GeminiUsageLimits,
} from "./gemini-web";
import { resolveDevboxMcp } from "./devbox-mcp";
import type { ProviderConfirmation, ProviderEvent, ProviderMention } from "./provider";

type RpcMessage = {
  jsonrpc?: string;
  id?: string | number | null;
  method?: string;
  params?: Record<string, unknown>;
  result?: unknown;
  error?: { code: number; message: string };
};

type SessionState = {
  geminiContext: boolean;
  sessionId: string;
  accountId: string;
  cwd?: string;
  remoteCid: string | null;
  continuation: string | null;
  modelMode: number;
  abortController: AbortController | null;
};

type AccountRuntime = {
  id: string;
  email: string;
  client: GeminiWebClient;
  bootstrap: GeminiBootstrap;
  devboxMcp: GeminiMention;
  usage: GeminiUsageLimits | null;
};

export type SerializedGeminiAccount = {
  id: string;
  email: string;
  connected: boolean;
  tierCode?: number;
  devboxMcp?: { id: string; name: string };
  usage?: GeminiUsageLimits | null;
  error?: string;
};

type DevboxExecJournalEntry = {
  startedMs: number;
  finishedMs?: number;
  code: string;
  output?: string;
  errorText?: string;
  box?: string;
  items?: unknown[];
};

type WakeupReceipt = {
  startedMs: number;
  turn: string;
  id: string;
  at: string;
  reason: string;
};

// Only the authenticated Devbox writes this journal. Gemini's answer may
// quote an arbitrary time, and is never evidence that a wake-up was set.
async function readWakeups(path: string): Promise<WakeupReceipt[]> {
  if (!path) return [];
  const raw = await readFile(path, "utf8").catch(() => "");
  const entries: WakeupReceipt[] = [];
  for (const line of raw.split("\n")) {
    if (!line) continue;
    try {
      const w = JSON.parse(line);
      if (typeof w?.id === "string" && w.id && typeof w.turn === "string" &&
          typeof w.at === "string" && Number.isFinite(Date.parse(w.at)) &&
          typeof w.reason === "string" && Number.isFinite(w.startedMs)) entries.push(w);
    } catch {
      // Ignore a partial append.
    }
  }
  return entries;
}

type UserMessage = { id: string; type: "agentMessage"; delivery: "async" };

// Live reconciliation reads only complete new records. Replay starts at zero.
async function readMessages(path: string, offset = 0) {
  const byTurn = new Map<string, UserMessage[]>();
  const file = path && await open(path, "r").catch(() => null);
  if (file) {
    try {
      const { size } = await file.stat();
      if (size > offset) {
        const data = Buffer.alloc(size - offset);
        const { bytesRead } = await file.read(data, 0, data.length, offset);
        const complete = data.subarray(0, bytesRead).lastIndexOf(10) + 1;
        for (const line of data.toString("utf8", 0, complete).split("\n")) {
          if (!line) continue;
          try {
            const { turn, items } = JSON.parse(line);
            if (typeof turn !== "string" || !Array.isArray(items)) continue;
            const batch = byTurn.get(turn) ?? [];
            for (const item of items) {
              if (item?.type === "agentMessage" && item.delivery === "async" &&
                  typeof item.id === "string" && item.id) batch.push(item);
            }
            byTurn.set(turn, batch);
          } catch { /* Ignore a torn append. */ }
        }
        offset += complete;
      }
    } finally {
      await file.close();
    }
  }
  return { byTurn, offset };
}

function applyWakeup(tool: GeminiConversationTool, receipt?: WakeupReceipt) {
  if (!receipt) {
    tool.status = "failed";
    tool.output = "No Devbox receipt. Mekugi did not schedule this wake-up.";
    return;
  }
  tool.args = { reason: receipt.reason };
  tool.output = JSON.stringify({ id: receipt.id, at: receipt.at });
}

function defaultDevboxJournalPath(): string {
  if (process.env.MEKUGI_DEVBOX_HISTORY_PATH?.trim()) {
    return process.env.MEKUGI_DEVBOX_HISTORY_PATH.trim();
  }
  const stateHome = process.env.XDG_STATE_HOME?.trim() || join(homedir(), ".local", "state");
  return join(stateHome, "mekugi", "devbox-exec-history.jsonl");
}

// Gemini reports only the tool name. Carry an opaque chat label in the
// JavaScript that Devbox journals, without putting account IDs in scripts.
function devboxMarker(session: Pick<SessionState, "accountId" | "sessionId">): string {
  const key = JSON.stringify([session.accountId, session.sessionId]);
  return "// mekugi-chat:" + createHash("sha256").update(key).digest("hex").slice(0, 24);
}

function yieldedCell(entry?: DevboxExecJournalEntry) {
  // Only the Devbox result header identifies a cell, never command stdout.
  const header = entry?.output?.split("\n", 2);
  const prefix = "Script running with cell ID ";
  if (entry && header?.[0]?.startsWith("Wall time: ") && header[1]?.startsWith(prefix)) {
    return { cellId: header[1].slice(prefix.length).trim(), startedMs: entry.startedMs };
  }
}

// Only the connector's per-chat log records which messages had reached
// the user when they stopped a turn. Devbox may finish writing later.
type CancelledTurn = { cancelledTurn: string; delivered: string[] };

async function readDevboxExecJournal(
  path: string,
  marker: string,
  cancelled?: Map<string, Set<string>>,
): Promise<DevboxExecJournalEntry[]> {
  if (!path) return [];
  let raw = "";
  try {
    raw = await readFile(path, "utf8");
  } catch {
    return [];
  }
  const entries: DevboxExecJournalEntry[] = [];
  for (const line of raw.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    try {
      const parsed = JSON.parse(trimmed) as Partial<DevboxExecJournalEntry & CancelledTurn>;
      if (cancelled && typeof parsed.cancelledTurn === "string" && Array.isArray(parsed.delivered)) {
        cancelled.set(parsed.cancelledTurn, new Set(parsed.delivered));
        continue;
      }
      if (typeof parsed.startedMs === "number" && typeof parsed.code === "string" && parsed.code.trim()) {
        const labels = parsed.code.split("\n").filter((line) => line.startsWith("// mekugi-chat:"));
        if (labels.length !== 1 || labels[0]!.trimEnd() !== marker) continue;
        entries.push({
          startedMs: parsed.startedMs,
          finishedMs: typeof parsed.finishedMs === "number" ? parsed.finishedMs : undefined,
          code: parsed.code,
          output: typeof parsed.output === "string" ? parsed.output : undefined,
          errorText: typeof parsed.errorText === "string" ? parsed.errorText : undefined,
          box: typeof parsed.box === "string" && parsed.box.trim() ? parsed.box.trim() : undefined,
          items: Array.isArray(parsed.items) && parsed.items.length ? parsed.items : undefined,
        });
      }
    } catch {
      // Ignore malformed lines.
    }
  }
  return entries;
}

function resolveDevboxToolName(
  rawToolName: string,
  serverName: string | undefined,
  devboxName?: string,
): { serverName: string; toolName: string; isExec: boolean } {
  const normalized = normalizeMcpServerToolName(rawToolName);
  const lowName = normalized.toLowerCase();
  const lowServer = (serverName ?? "").trim().toLowerCase();
  const lowDevbox = (devboxName ?? "").trim().toLowerCase();
  const isDevboxServer =
    !lowServer ||
    lowServer === "mekugi devbox" ||
    lowServer === "mekugi-mcp" ||
    (lowDevbox !== "" && lowServer === lowDevbox);
  const connectorOnly = isDevboxServer && (
    lowName === "mekugi devbox" ||
    (lowDevbox !== "" && lowName === lowDevbox) ||
    lowName.startsWith("custom_mcp__")
  );
  const isExec = isDevboxServer && lowName === "exec";
  return {
    serverName: isDevboxServer ? "Mekugi Devbox" : serverName || "mekugi-mcp",
    toolName: connectorOnly ? "tool" : isExec ? "exec" : normalized,
    isExec,
  };
}

function receiptKey(entry: DevboxExecJournalEntry): string {
  return `${entry.startedMs}:${entry.finishedMs ?? 0}:${createHash("sha256").update(entry.code).digest("hex")}`;
}

// The shared journal rotates. Retain only this chat's receipts, not a copy of
// Gemini's transcript. A torn final line must not swallow the next append.
async function retainReceipts(path: string, entries: (DevboxExecJournalEntry | CancelledTurn)[]) {
  if (!path || !entries.length) return;
  try {
    await mkdir(dirname(path), { recursive: true, mode: 0o700 });
    await appendFile(path, "\n" + entries.map((e) => JSON.stringify(e)).join("\n"), { mode: 0o600 });
  } catch {
    console.error("Could not retain Gemini Devbox receipts for replay.");
  }
}

// Gemini may date a step at either end of execution. Reserve the closest
// endpoints across all calls before assigning less certain matches.
function matchReceipts(tools: GeminiConversationTool[], entries: DevboxExecJournalEntry[]) {
  const matches = new Map<GeminiConversationTool, DevboxExecJournalEntry>();
  const used = new Set<DevboxExecJournalEntry>();
  const candidates: { tool: GeminiConversationTool; entry: DevboxExecJournalEntry; delta: number }[] = [];
  const endpoints = entries.flatMap((entry) => {
    const times = [{ time: entry.startedMs, entry }];
    if (entry.finishedMs) times.push({ time: entry.finishedMs, entry });
    return times;
  }).sort((a, b) => a.time - b.time);
  let first = 0;
  for (const tool of tools.toSorted((a, b) => (a.timestampMs ?? 0) - (b.timestampMs ?? 0))) {
    const time = tool.timestampMs;
    if (!time) continue;
    while (first < endpoints.length && endpoints[first]!.time < time - 15_000) first++;
    for (let i = first; i < endpoints.length && endpoints[i]!.time <= time + 15_000; i++) {
      const point = endpoints[i]!;
      candidates.push({ tool, entry: point.entry, delta: Math.abs(point.time - time) });
    }
  }
  for (const { tool, entry } of candidates.sort((a, b) => a.delta - b.delta)) {
    if (matches.has(tool) || used.has(entry)) continue;
    matches.set(tool, entry);
    used.add(entry);
  }
  return matches;
}

type DraftSessionEntry = {
  geminiContext?: boolean;
  cid: string;
  accountId?: string;
};

type DraftSessionMapData = Record<string, string | DraftSessionEntry>;

class DraftSessionMapStore {
  private readonly serial = new SerialQueue();
  private draftToEntry = new Map<string, DraftSessionEntry>();
  private cidToDraft = new Map<string, string>();

  constructor(private readonly filePath: string) {}

  private async reload(): Promise<void> {
    if (!this.filePath) return;
    this.draftToEntry.clear();
    this.cidToDraft.clear();
    try {
      const raw = await readFile(this.filePath, "utf8");
      if (!raw.trim()) return;
      const parsed = JSON.parse(raw) as DraftSessionMapData;
      if (parsed && typeof parsed === "object") {
        for (const [draftId, val] of Object.entries(parsed)) {
          if (!draftId) continue;
          if (typeof val === "string" && val) {
            this.draftToEntry.set(draftId, { cid: val });
            this.cidToDraft.set(val, draftId);
          } else if (val && typeof val === "object" && typeof val.cid === "string" && val.cid) {
            const entry: DraftSessionEntry = {
              cid: val.cid,
              ...(val.geminiContext === false ? { geminiContext: false } : {}),
              ...(typeof val.accountId === "string" && val.accountId
                ? { accountId: val.accountId }
                : {}),
            };
            this.draftToEntry.set(draftId, entry);
            this.cidToDraft.set(entry.cid, draftId);
          }
        }
      }
    } catch (err) {
      if (!(err instanceof SyntaxError) && (err as NodeJS.ErrnoException).code !== "ENOENT") throw err;
      // Missing or corrupt map: rebuild as sessions run.
    }
  }

  // Atomic rename protects readers, but two connectors must also
  // serialize the full read-modify-write to avoid losing each other's IDs.
  private mutate(change: () => boolean): Promise<void> {
    return this.serial.run(async () => {
      if (!this.filePath) {
        change();
        return;
      }
      await mkdir(dirname(this.filePath), { recursive: true, mode: 0o700 });
      const lock = this.filePath + ".lock";
      for (let attempt = 0; ; attempt++) {
        try {
          await (await open(lock, "wx", 0o600)).close();
          break;
        } catch (err) {
          if ((err as NodeJS.ErrnoException).code !== "EEXIST" || attempt >= 100) throw err;
          const info = await stat(lock).catch(() => undefined);
          if (info && Date.now() - info.mtimeMs > 30_000) await unlink(lock).catch(() => {});
          await Bun.sleep(20);
        }
      }
      try {
        await this.reload();
        if (change()) await writeJsonFileAtomic(this.filePath, Object.fromEntries(this.draftToEntry));
      } finally {
        await unlink(lock);
      }
    });
  }

  resolveEntry(sessionId: string): Promise<DraftSessionEntry | undefined> {
    return this.serial.run(async () => {
      await this.reload();
      return this.draftToEntry.get(this.cidToDraft.get(sessionId) ?? sessionId);
    });
  }

  aliases(): Promise<Map<string, string>> {
    return this.serial.run(async () => {
      await this.reload();
      return new Map(this.cidToDraft);
    });
  }

  setMapping(draftId: string, cid: string, accountId: string, geminiContext = true): Promise<void> {
    if (!draftId.startsWith("gemini-draft:") || !cid) return Promise.resolve();
    return this.mutate(() => {
      const prev = this.draftToEntry.get(draftId);
      if (prev && prev.cid === cid && prev.accountId === accountId) return false;
      if (prev) this.cidToDraft.delete(prev.cid);
      this.draftToEntry.set(draftId, { cid, accountId, geminiContext });
      this.cidToDraft.set(cid, draftId);
      return true;
    });
  }

  removeMapping(sessionId: string): Promise<void> {
    return this.mutate(() => {
      const draft = this.cidToDraft.get(sessionId) ?? sessionId;
      const entry = this.draftToEntry.get(draft);
      if (!entry) return false;
      this.cidToDraft.delete(entry.cid);
      return this.draftToEntry.delete(draft);
    });
  }
}

async function firstTurnInstructions(home: string, cwd?: string): Promise<string> {
  const sources = [
    join(home, ".agents", "memories", "CORE.md"),
    join(home, ".agents", "memories", "INDEX.md"),
    join(home, ".codex", "AGENTS.md"),
  ];
  if (cwd && isAbsolute(cwd)) sources.push(join(cwd, "AGENTS.md"));

  const files = await Promise.all(sources.map(async (path) => {
    // O_NOFOLLOW covers the file, not a symlinked parent directory.
    let file;
    try {
      const parent = dirname(path);
      if ((await realpath(parent)) !== parent) return "";
      file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
    } catch (err) {
      const code = (err as NodeJS.ErrnoException).code;
      if (code === "ENOENT" || code === "ELOOP") return "";
      throw err;
    }
    try {
      if (!(await file.stat()).isFile()) return "";
      const text = await file.readFile("utf8");
      return text.trim() ? `### ${path}\n\n${text}` : "";
    } finally {
      await file.close();
    }
  }));
  return files.filter(Boolean).join("\n\n");
}

export type GeminiAcpAdapterOptions = {
  instructionHome: string;
  devboxJournalPath: string;
  cookieFile: string;
  draftSessionsFile?: string;
  devboxMcpId?: string;
  devboxMcpName?: string;
  endpoints?: Partial<GeminiEndpoints>;
  emit: (msg: RpcMessage) => void;
};

type PromptBlock = {
  type?: string;
  data?: string;
  mimeType?: string;
  resource?: { blob?: string; text?: string; mimeType?: string };
  _meta?: { "mekugi.dev/attachment"?: { name?: string } };
};

function promptUpload(block: PromptBlock, index: number) {
  const kind = block?.type;
  if (kind !== "image" && kind !== "audio" && kind !== "resource") return [];
  const resource = kind === "resource" ? block.resource : undefined;
  const text = resource?.text;
  const data = typeof text === "string" ? Buffer.from(text).toString("base64")
    : kind === "resource" ? resource?.blob : block.data;
  if (typeof data !== "string" || !data) return [];
  const mime = kind === "resource" ? block.resource?.mimeType : block.mimeType;
  const mimeType = (typeof mime === "string" && mime.trim())
    || (kind === "image" ? "image/png" : typeof text === "string" ? "text/plain" : "application/octet-stream");
  const label = block._meta?.["mekugi.dev/attachment"]?.name;
  const ext = mimeType.split("/")[1]?.split(/[+;]/)[0] || "bin";
  const name = typeof label === "string" && label.trim()
    ? label : `${kind}-${index + 1}.${ext}`;
  return [{ data, mimeType, name }];
}

function defaultCookieFile(): string {
  const xdg = process.env.XDG_STATE_HOME?.trim();
  const base = xdg || join(homedir(), ".local", "state");
  return join(base, "mekugi", "gemini", "cookies.json");
}

function normalizeAccountId(email: string, fallback = "default"): string {
  const clean = email.trim().toLowerCase();
  return clean || fallback;
}

export function selectBestGeminiAccount<
  T extends { id: string; connected?: boolean; usage?: GeminiUsageLimits | null },
>(accounts: readonly T[]): T | null {
  let best: T | null = null;
  let bestCombined = -1;
  let bestFive = -1;
  let bestWeekly = -1;
  for (const acc of accounts) {
    if (acc.connected === false) continue;
    const five = acc.usage?.fiveHour?.remainingPercent ?? 100;
    const weekly = acc.usage?.weekly?.remainingPercent ?? 100;
    const combined = five + weekly;
    if (
      !best ||
      combined > bestCombined ||
      (combined === bestCombined && five > bestFive) ||
      (combined === bestCombined && five === bestFive && weekly > bestWeekly)
    ) {
      best = acc;
      bestCombined = combined;
      bestFive = five;
      bestWeekly = weekly;
    }
  }
  return best;
}

function formatUsageDescription(usage: GeminiUsageLimits | null): string | undefined {
  if (!usage) return undefined;
  const parts: string[] = [];
  if (usage.fiveHour) parts.push(`5h ${usage.fiveHour.remainingPercent}% left`);
  if (usage.weekly) parts.push(`wk ${usage.weekly.remainingPercent}% left`);
  return parts.length ? parts.join(" · ") : undefined;
}

function modelToConfigOption(models: GeminiModel[], currentMode: number) {
  const current = models.find((m) => m.mode === currentMode) ?? models[0];
  return {
    id: "model",
    name: "Model",
    category: "model",
    type: "select",
    currentValue: current ? String(current.mode) : String(currentMode),
    options: models.map((m) => ({
      value: String(m.mode),
      name: m.displayName || `Mode ${m.mode}`,
      description: m.description || undefined,
    })),
  };
}

function normalizeMcpServerToolName(rawName: string): string {
  const trimmed = rawName.trim();
  const stripped = trimmed.replace(/^mcp__[^_]+__/, "");
  return stripped || trimmed;
}

export class GeminiAcpAdapter {
  private readonly instructionHome: string;
  private readonly devboxJournalPath: string;
  private readonly receiptDir: string;
  private readonly receiptWrites = new SerialQueue();
  private readonly cookieStore: MultiAccountCookieStore;
  private readonly draftMapStore: DraftSessionMapStore;
  private readonly devboxMcpId?: string;
  private readonly devboxMcpName?: string;
  private readonly endpoints?: Partial<GeminiEndpoints>;
  private readonly emit: (msg: RpcMessage) => void;

  private readonly accounts = new Map<string, AccountRuntime>();
  private readonly recordings = new Map<string, GeminiSpeech>();
  private readonly accountErrors = new Map<string, { email: string; error: string }>();
  private readonly cidToAccount = new Map<string, string>();
  private readonly pendingClientRequests = new Map<
    string,
    { resolve: (result: unknown) => void; reject: (err: Error) => void }
  >();
  private clientReqSeq = 0;
  private readonly sessions = new Map<string, SessionState>();

  constructor(options: GeminiAcpAdapterOptions) {
    this.instructionHome = options.instructionHome;
    this.devboxJournalPath = options.devboxJournalPath;
    this.cookieStore = new MultiAccountCookieStore(options.cookieFile);
    const draftPath =
      options.draftSessionsFile ??
      (options.cookieFile ? join(dirname(options.cookieFile), "draft-sessions.json") : "");
    this.draftMapStore = new DraftSessionMapStore(draftPath);
    this.receiptDir = draftPath ? join(dirname(draftPath), "devbox-receipts") : "";
    this.devboxMcpId = options.devboxMcpId;
    this.devboxMcpName = options.devboxMcpName;
    this.endpoints = options.endpoints;
    this.emit = options.emit;
  }

  close(): void {
    for (const speech of this.recordings.values()) speech.close();
    this.recordings.clear();
    for (const session of this.sessions.values()) {
      session.abortController?.abort();
      session.abortController = null;
    }
    for (const acc of this.accounts.values()) {
      acc.client.stopRotation();
    }
    for (const pending of this.pendingClientRequests.values()) {
      pending.reject(new Error("Gemini adapter closed."));
    }
    this.pendingClientRequests.clear();
  }

  private requestPermission(
    sessionId: string,
    confirmation: ProviderConfirmation,
    signal?: AbortSignal,
  ): Promise<{ outcome?: { outcome?: string; optionId?: string } }> {
    const reqId = `gemini-perm-${++this.clientReqSeq}`;
    return new Promise((resolve, reject) => {
      if (signal?.aborted) {
        reject(new Error("Permission request cancelled."));
        return;
      }
      const onAbort = () => {
        if (this.pendingClientRequests.delete(reqId)) {
          reject(new Error("Permission request cancelled."));
        }
      };
      signal?.addEventListener("abort", onAbort, { once: true });
      this.pendingClientRequests.set(reqId, {
        resolve: (result) => {
          signal?.removeEventListener("abort", onAbort);
          resolve((result ?? {}) as { outcome?: { outcome?: string; optionId?: string } });
        },
        reject: (err) => {
          signal?.removeEventListener("abort", onAbort);
          reject(err);
        },
      });
      this.emit({
        jsonrpc: "2.0",
        id: reqId,
        method: "session/request_permission",
        params: {
          sessionId,
          toolCall: {
            toolCallId: confirmation.cardUrl,
            title: confirmation.title,
            kind: confirmation.appName || "Review action",
            rawInput: confirmation.details
              ? { app: confirmation.appName, details: confirmation.details }
              : { app: confirmation.appName },
          },
          options: confirmation.options.map((opt) => ({
            optionId: opt.id,
            name: opt.label,
            kind: opt.kind,
          })),
        },
      });
    });
  }

  private reply(id: string | number | null | undefined, result: unknown): void {
    if (id === undefined || id === null) return;
    this.emit({ jsonrpc: "2.0", id, result });
  }

  private replyError(
    id: string | number | null | undefined,
    code: number,
    message: string,
  ): void {
    if (id === undefined || id === null) return;
    this.emit({ jsonrpc: "2.0", id, error: { code, message } });
  }

  private receiptLocation(accountId: string, id: string) {
    const marker = devboxMarker({ accountId, sessionId: id });
    // A draft UUID survives a cancelled first turn even when its owner
    // mapping hasn't been saved yet. Reads still require the account marker.
    const key = id.startsWith("gemini-draft:")
      ? createHash("sha256").update(id).digest("hex")
      : marker.slice("// mekugi-chat:".length);
    const chat = marker.slice("// mekugi-chat:".length);
    const wakeupPath = this.devboxJournalPath
      ? join(dirname(this.devboxJournalPath), "devbox-wakeups", chat + ".jsonl")
      : "";
    const messagePath = this.devboxJournalPath
      ? join(dirname(this.devboxJournalPath), "devbox-messages", chat + ".jsonl")
      : "";
    return { marker, chat, wakeupPath, messagePath, path: this.receiptDir ? join(this.receiptDir, key + ".jsonl") : "" };
  }

  private publishMessage(sessionId: string, item: UserMessage) {
    this.notifyUpdate(sessionId, {
      sessionUpdate: "tool_call_update",
      toolCallId: "devbox-message:" + item.id,
      status: "completed",
      mekugiItems: [item],
    });
  }

  private notifyUpdate(sessionId: string, update: Record<string, unknown>): void {
    this.emit({
      jsonrpc: "2.0",
      method: "session/update",
      params: { sessionId, update },
    });
  }

  private defaultAccount(): AccountRuntime | null {
    return selectBestGeminiAccount([...this.accounts.values()]);
  }

  private ensureAccount(preferredAccountId?: string): AccountRuntime {
    if (preferredAccountId) {
      const hit = this.accounts.get(preferredAccountId.trim().toLowerCase());
      if (hit) return hit;
    }
    const best = this.defaultAccount();
    if (!best) {
      throw new Error(
        "Gemini is not authenticated. Import Google session cookies for an account with Mekugi Devbox connected.",
      );
    }
    return best;
  }

  private serializeAccounts(): SerializedGeminiAccount[] {
    const out: SerializedGeminiAccount[] = [];
    for (const acc of this.accounts.values()) {
      out.push({
        id: acc.id,
        email: acc.email || acc.id,
        connected: true,
        tierCode: acc.bootstrap.tierCode,
        devboxMcp: { id: acc.devboxMcp.id, name: acc.devboxMcp.name },
        usage: acc.usage,
      });
    }
    for (const [id, err] of this.accountErrors) {
      if (this.accounts.has(id)) continue;
      out.push({
        id,
        email: err.email || id,
        connected: false,
        error: err.error,
      });
    }
    return out;
  }

  private buildConfigOptions(account: AccountRuntime, modelMode: number) {
    const models = account.bootstrap.models ?? [];
    const out: Record<string, unknown>[] = [];
    if (models.length) {
      out.push(modelToConfigOption(models, modelMode));
    }
    if (this.accounts.size > 0) {
      out.push({
        id: "account",
        name: "Account",
        category: "account",
        type: "select",
        currentValue: account.id,
        options: [...this.accounts.values()].map((acc) => ({
          value: acc.id,
          name: acc.email || acc.id,
          description: formatUsageDescription(acc.usage),
        })),
      });
    }
    return out;
  }

  private buildAuthSummary() {
    const best = this.defaultAccount();
    return {
      authenticated: this.accounts.size > 0,
      email: best?.email,
      devboxMcp: best ? { id: best.devboxMcp.id, name: best.devboxMcp.name } : undefined,
      defaultAccountId: best?.id,
      accounts: this.serializeAccounts(),
      configOptions: best ? this.buildConfigOptions(best, best.bootstrap.defaultModel.mode) : [],
    };
  }

  private async connectAccount(state: CookieState, fallbackId = "default"): Promise<AccountRuntime> {
    let resolvedId = fallbackId;
    const client = new GeminiWebClient(state, {
      endpoints: this.endpoints,
      onSave: (next) => this.cookieStore.updateAccountState(resolvedId, next),
    });
    const bootstrap = await client.init();
    const accountId = normalizeAccountId(bootstrap.email, fallbackId);
    resolvedId = accountId;
    if (isFreeGeminiAccount(bootstrap)) {
      client.stopRotation();
      const message = `Free Gemini plan excluded for ${bootstrap.email || accountId} (Pro or paid plan required).`;
      this.accounts.delete(accountId);
      await this.cookieStore.removeAccount(accountId).catch(() => {});
      this.accountErrors.set(accountId, { email: bootstrap.email || accountId, error: message });
      throw new Error(message);
    }
    const mentions = await client.listMentions();
    const devbox = resolveDevboxMcp(mentions, {
      mcpId: this.devboxMcpId,
      mcpName: this.devboxMcpName,
    });
    if (!devbox) {
      client.stopRotation();
      const message = `Mekugi Devbox MCP connector is not connected on Gemini account ${bootstrap.email || "(unknown)"}. Connect Mekugi Devbox in Gemini settings first.`;
      await this.cookieStore.upsertAccount({
        id: accountId,
        email: bootstrap.email || accountId,
        state: client.cookieState(),
        updatedAt: Date.now(),
      });
      this.accountErrors.set(accountId, { email: bootstrap.email || accountId, error: message });
      throw new Error(message);
    }
    const usage = await client.getUsageLimits().catch(() => null);
    const prev = this.accounts.get(accountId);
    if (prev) prev.client.stopRotation();

    const runtime: AccountRuntime = {
      id: accountId,
      email: bootstrap.email || accountId,
      client,
      bootstrap,
      devboxMcp: devbox,
      usage,
    };
    this.accounts.set(accountId, runtime);
    this.accountErrors.delete(accountId);
    await this.cookieStore.upsertAccount({
      id: accountId,
      email: runtime.email,
      state: client.cookieState(),
      updatedAt: Date.now(),
    });
    client.startRotation();
    return runtime;
  }

  private async discoverAccountsFromCookies(
    parsed: ReturnType<typeof parseGoogleCookies>,
    maxAuthUsers = 10,
    options?: { selectedAuthUsers?: Set<number>; selectedEmails?: Set<string> },
  ): Promise<{
    connected: AccountRuntime[];
    skipped: Array<{ id: string; email: string; reason: string }>;
  }> {
    const limit = Math.max(1, Math.min(20, Math.floor(maxAuthUsers)));
    const seen = new Set<string>();
    const connected: AccountRuntime[] = [];
    const skipped: Array<{ id: string; email: string; reason: string }> = [];
    let firstInitError: unknown = null;
    let consecutiveInitErrors = 0;

    const hasSelection =
      Boolean(options?.selectedAuthUsers && options.selectedAuthUsers.size > 0) ||
      Boolean(options?.selectedEmails && options.selectedEmails.size > 0);
    for (let authUser = 0; authUser < limit; authUser++) {
      if (
        options?.selectedAuthUsers &&
        options.selectedAuthUsers.size > 0 &&
        !options.selectedAuthUsers.has(authUser)
      ) {
        continue;
      }
      let resolvedId = authUser === 0 ? "default" : `account-${authUser}`;
      const state: CookieState = {
        authUser,
        cookies: parsed.map((c) => ({ ...c })),
      };
      const client = new GeminiWebClient(state, {
        endpoints: this.endpoints,
        onSave: (next) => this.cookieStore.updateAccountState(resolvedId, next),
      });

      let bootstrap: GeminiBootstrap;
      try {
        bootstrap = await client.init();
        consecutiveInitErrors = 0;
      } catch (err) {
        client.stopRotation();
        if (!firstInitError) firstInitError = err;
        consecutiveInitErrors += 1;
        if (connected.length > 0 || skipped.length > 0 || consecutiveInitErrors >= 2) {
          break;
        }
        continue;
      }

      const accountId = normalizeAccountId(bootstrap.email, resolvedId);
      resolvedId = accountId;
      if (seen.has(accountId)) {
        client.stopRotation();
        break;
      }
      seen.add(accountId);

      if (hasSelection && options?.selectedEmails && options.selectedEmails.size > 0) {
        const normalizedEmail = (bootstrap.email || accountId).trim().toLowerCase();
        if (!options.selectedEmails.has(normalizedEmail) && !options.selectedEmails.has(accountId)) {
          client.stopRotation();
          skipped.push({
            id: accountId,
            email: bootstrap.email || accountId,
            reason: "Not selected",
          });
          continue;
        }
      }

      if (isFreeGeminiAccount(bootstrap)) {
        client.stopRotation();
        this.accounts.delete(accountId);
        await this.cookieStore.removeAccount(accountId).catch(() => {});
        skipped.push({
          id: accountId,
          email: bootstrap.email || accountId,
          reason: "Free plan excluded (Pro or paid plan required)",
        });
        continue;
      }

      let mentions: GeminiMention[];
      try {
        mentions = await client.listMentions();
      } catch (err) {
        client.stopRotation();
        const reason = err instanceof Error ? err.message : String(err);
        skipped.push({ id: accountId, email: bootstrap.email || accountId, reason });
        continue;
      }

      const devbox = resolveDevboxMcp(mentions, {
        mcpId: this.devboxMcpId,
        mcpName: this.devboxMcpName,
      });
      if (!devbox) {
        client.stopRotation();
        skipped.push({
          id: accountId,
          email: bootstrap.email || accountId,
          reason: "Mekugi Devbox MCP not connected",
        });
        continue;
      }

      const usage = await client.getUsageLimits().catch(() => null);
      const prev = this.accounts.get(accountId);
      if (prev) prev.client.stopRotation();

      const runtime: AccountRuntime = {
        id: accountId,
        email: bootstrap.email || accountId,
        client,
        bootstrap,
        devboxMcp: devbox,
        usage,
      };
      this.accounts.set(accountId, runtime);
      this.accountErrors.delete(accountId);
      await this.cookieStore.upsertAccount({
        id: accountId,
        email: runtime.email,
        state: client.cookieState(),
        updatedAt: Date.now(),
      });
      client.startRotation();
      connected.push(runtime);
    }

    if (connected.length === 0) {
      if (skipped.length > 0) {
        const emails = skipped.map((s) => s.email).join(", ");
        throw new Error(
          `Found ${skipped.length} Google account(s) (${emails}), but none have Mekugi Devbox MCP connected. Connect Mekugi Devbox in Gemini settings first.`,
        );
      }
      if (firstInitError instanceof Error) throw firstInitError;
      throw new Error("No authenticated Google accounts found in cookies.");
    }

    return { connected, skipped };
  }

  private async refreshAllUsage(): Promise<void> {
    await Promise.all(
      [...this.accounts.values()].map(async (acc) => {
        const next = await acc.client.getUsageLimits().catch(() => null);
        if (next) acc.usage = next;
      }),
    );
  }

  async handleMessage(msg: RpcMessage): Promise<void> {
    if (!msg.method && msg.id !== undefined && msg.id !== null) {
      const pending = this.pendingClientRequests.get(String(msg.id));
      if (pending) {
        this.pendingClientRequests.delete(String(msg.id));
        if (msg.error) {
          pending.reject(new Error(msg.error.message || "Client permission request failed."));
        } else {
          pending.resolve(msg.result);
        }
      }
      return;
    }
    const method = msg.method ?? "";
    const params = { ...msg.params };
    try {
      if (typeof params.sessionId === "string" && params.sessionId.startsWith("c_")) {
        const aliases = await this.draftMapStore.aliases();
        params.sessionId = aliases.get(params.sessionId) ?? params.sessionId;
      }
      switch (method) {
        // Private bridge methods, never exposed through the ACP proxy.
        case "session/resolve":
          this.reply(msg.id, { sessionId: params.sessionId });
          return;
        case "dictation/open": {
          const id = String(params.id);
          const accountId = typeof params.sessionId === "string"
            ? this.sessions.get(params.sessionId)?.accountId : params.accountId;
          const account = typeof accountId === "string" && this.accounts.get(accountId);
          if (!account || this.recordings.has(id)) throw new Error("Unknown Gemini dictation target.");
          const speech = new GeminiSpeech(account.client);
          this.recordings.set(id, speech);
          try {
            await speech.open();
            this.reply(msg.id, { ready: true });
          } catch (error) {
            if (this.recordings.delete(id)) speech.close();
            throw error;
          }
          return;
        }
        case "dictation/send":
        case "dictation/read": {
          const speech = this.recordings.get(String(params.id));
          if (!speech) throw new Error("Unknown Gemini recording.");
          if (method === "dictation/send") {
            await speech.send(params.audio as string[], params.stop === true);
            this.reply(msg.id, {});
          } else {
            this.reply(msg.id, (await speech.events.next()).value);
          }
          return;
        }
        case "dictation/close": {
          const id = String(params.id);
          this.recordings.get(id)?.close();
          this.recordings.delete(id);
          return;
        }
        case "initialize": {
          this.reply(msg.id, {
            protocolVersion: 1,
            agentInfo: { name: "gemini", title: "Gemini" },
            agentCapabilities: {
              loadSession: true,
              sessionCapabilities: {
                list: {},
                close: {},
                setTitle: {},
              },
              promptCapabilities: { image: true, audio: true, embeddedContext: true },
            },
            authMethods: [
              {
                id: "gemini-cookies",
                name: "Google session cookies",
                description:
                  "Sign in with Google cookies from a Gemini account that has Mekugi Devbox connected.",
              },
            ],
          });
          return;
        }
        case "authenticate": {
          if (params.clear === true) {
            const targetId =
              typeof params.accountId === "string" ? params.accountId.trim().toLowerCase() : "";
            if (targetId) {
              const existing = this.accounts.get(targetId);
              if (existing) {
                existing.client.stopRotation();
                this.accounts.delete(targetId);
              }
              this.accountErrors.delete(targetId);
              await this.cookieStore.removeAccount(targetId).catch(() => {});
              this.reply(msg.id, {
                cleared: true,
                removedAccountId: targetId,
                ...this.buildAuthSummary(),
              });
              return;
            }
            for (const acc of this.accounts.values()) {
              acc.client.stopRotation();
            }
            this.accounts.clear();
            this.accountErrors.clear();
            await this.cookieStore.clear().catch(() => {});
            this.reply(msg.id, { authenticated: false, cleared: true, accounts: [] });
            return;
          }
          if (params.statusOnly === true) {
            if (params.refreshUsage === true && this.accounts.size > 0) {
              await this.refreshAllUsage();
            }
            this.reply(msg.id, this.buildAuthSummary());
            return;
          }
          const rawCookies = typeof params.cookies === "string" ? params.cookies.trim() : "";
          if (rawCookies) {
            const parsed = parseGoogleCookies(rawCookies);
            if (!parsed.length) {
              this.replyError(msg.id, -32602, "No valid Google cookies found in input.");
              return;
            }
            if (params.discoverAllAccounts === true) {
              const maxAuthUsers =
                typeof params.maxAuthUsers === "number" && Number.isFinite(params.maxAuthUsers)
                  ? params.maxAuthUsers
                  : 10;
              const selectedAuthUsers = Array.isArray(params.selectedAuthUsers)
                ? new Set(
                    params.selectedAuthUsers.filter(
                      (n): n is number => typeof n === "number" && Number.isInteger(n) && n >= 0,
                    ),
                  )
                : undefined;
              const selectedEmails = Array.isArray(params.selectedEmails)
                ? new Set(
                    params.selectedEmails
                      .filter((s): s is string => typeof s === "string")
                      .map((s) => s.trim().toLowerCase())
                      .filter(Boolean),
                  )
                : undefined;
              const { connected, skipped } = await this.discoverAccountsFromCookies(
                parsed,
                maxAuthUsers,
                {
                  ...(selectedAuthUsers?.size ? { selectedAuthUsers } : {}),
                  ...(selectedEmails?.size ? { selectedEmails } : {}),
                },
              );
              const summary = this.buildAuthSummary();
              this.reply(msg.id, {
                ...summary,
                discoveredCount: connected.length,
                connectedEmails: connected.map((a) => a.email),
                skippedAccounts: skipped,
              });
              return;
            }
            const authUser =
              typeof params.authUser === "number" &&
              Number.isInteger(params.authUser) &&
              params.authUser >= 0
                ? params.authUser
                : 0;
            const state: CookieState = { authUser, cookies: parsed };
            const runtime = await this.connectAccount(state);
            this.reply(msg.id, {
              ...this.buildAuthSummary(),
              accountId: runtime.id,
              email: runtime.email,
              devboxMcp: { id: runtime.devboxMcp.id, name: runtime.devboxMcp.name },
            });
            return;
          }

          const stored = await this.cookieStore.loadAll();
          if (!stored.length) {
            this.replyError(
              msg.id,
              -32000,
              "Gemini session cookies missing. Import Google cookies for an account with Mekugi Devbox connected.",
            );
            return;
          }

          const failures: string[] = [];
          await Promise.all(
            stored.map(async (entry) => {
              try {
                await this.connectAccount(entry.state, entry.id);
              } catch (err) {
                const message = err instanceof Error ? err.message : String(err);
                failures.push(message);
                this.accountErrors.set(entry.id, { email: entry.email || entry.id, error: message });
              }
            }),
          );
          if (this.accounts.size === 0) {
            this.replyError(
              msg.id,
              -32000,
              failures[0] || "Could not authenticate any saved Gemini account.",
            );
            return;
          }
          this.reply(msg.id, this.buildAuthSummary());
          return;
        }
        case "session/list": {
          if (this.accounts.size === 0) {
            this.ensureAccount();
          }
          const limit = typeof params.limit === "number" ? params.limit : 100;
          const perAccount = await Promise.all(
            [...this.accounts.values()].map(async (acc) => {
              try {
                const convs = await acc.client.listConversations(limit);
                return { acc, convs };
              } catch {
                return { acc, convs: [] };
              }
            }),
          );
          const aliases = await this.draftMapStore.aliases();
          const merged = new Map<
            string,
            {
              sessionId: string;
              cid: string;
              title: string;
              updatedAt: string;
              updatedMs: number;
              pinned: boolean;
              running: boolean;
              alert: boolean;
              unread: boolean;
            }
          >();
          for (const { acc, convs } of perAccount) {
            for (const c of convs) {
              this.cidToAccount.set(c.cid, acc.id);
              const sid = aliases.get(c.cid) ?? c.cid;
              const prev = merged.get(sid);
              if (!prev || c.updated > prev.updatedMs) {
                merged.set(sid, {
                  sessionId: sid,
                  cid: c.cid,
                  title: c.title,
                  updatedAt: new Date(c.updated).toISOString(),
                  updatedMs: c.updated,
                  pinned: Boolean(c.pinned),
                  running: Boolean(c.running),
                  alert: Boolean(c.alert),
                  unread: Boolean(c.unread),
                });
              }
            }
          }
          const sessions = [...merged.values()]
            .toSorted((a, b) => Number(b.pinned) - Number(a.pinned) || b.updatedMs - a.updatedMs)
            .slice(0, limit)
            .map(({ sessionId, cid, title, updatedAt, pinned, running, alert, unread }) => ({
              sessionId,
              title,
              updatedAt,
              _meta: { pinned, running, alert, unread, ...(cid !== sessionId && { remoteCid: cid }) },
            }));
          this.reply(msg.id, { sessions });
          return;
        }
        case "session/new": {
          const requestedAccount =
            typeof params.accountId === "string" ? params.accountId.trim().toLowerCase() : undefined;
          const cwd =
            typeof params.cwd === "string" && params.cwd.trim() ? params.cwd.trim() : undefined;
          const account = this.ensureAccount(requestedAccount);
          const sessionId = `gemini-draft:${crypto.randomUUID()}`;
          const state: SessionState = {
            sessionId,
            accountId: account.id,
            geminiContext: params.geminiContext !== false,
            cwd,
            remoteCid: null,
            continuation: null,
            modelMode: account.bootstrap.defaultModel.mode,
            abortController: null,
          };
          this.sessions.set(sessionId, state);
          this.reply(msg.id, {
            sessionId,
            accountId: account.id,
            geminiContext: state.geminiContext,
            configOptions: this.buildConfigOptions(account, state.modelMode),
          });
          return;
        }
        case "session/load": {
          const sessionId = typeof params.sessionId === "string" ? params.sessionId.trim() : "";
          if (!sessionId) {
            this.replyError(msg.id, -32602, "sessionId is required.");
            return;
          }
          const existing = this.sessions.get(sessionId);
          const draftEntry = await this.draftMapStore.resolveEntry(sessionId);
          // An interrupted first turn may leave no mapping. Never upload
          // local files on recovery without knowing the draft's preference.
          const geminiContext = existing?.geminiContext ??
            (draftEntry ? draftEntry.geminiContext !== false : !sessionId.startsWith("gemini-draft:"));
          const persistedCid = existing?.remoteCid ?? draftEntry?.cid ?? null;
          if (existing && !persistedCid) {
            const acc = this.ensureAccount(existing.accountId);
            this.reply(msg.id, {
              sessionId,
              configOptions: this.buildConfigOptions(acc, existing.modelMode),
            });
            return;
          }
          const lookupCid = persistedCid || sessionId;
          const preferredAccountId =
            existing?.accountId || draftEntry?.accountId || this.cidToAccount.get(lookupCid);
          const candidates: AccountRuntime[] = [];
          if (preferredAccountId) {
            const hit = this.accounts.get(preferredAccountId);
            if (hit) candidates.push(hit);
          }
          for (const acc of this.accounts.values()) {
            if (!candidates.includes(acc)) candidates.push(acc);
          }
          if (!candidates.length) {
            this.ensureAccount();
          }
          let loadedAcc: AccountRuntime | null = null;
          let detail: Awaited<ReturnType<GeminiWebClient["getConversation"]>> | null = null;
          let lastErr: unknown = null;
          for (const acc of candidates) {
            try {
              detail = await acc.client.getConversation(lookupCid);
              loadedAcc = acc;
              break;
            } catch (err) {
              lastErr = err;
            }
          }
          if (!detail || !loadedAcc) {
            const errMsg = lastErr instanceof Error ? lastErr.message : String(lastErr ?? "");
            if (sessionId.startsWith("gemini-draft:") && /\bcode\s+5\b/i.test(errMsg)) {
              await this.draftMapStore.removeMapping(sessionId);
              if (persistedCid) {
                await this.draftMapStore.removeMapping(persistedCid);
                this.cidToAccount.delete(persistedCid);
              }
              const acc = this.ensureAccount(preferredAccountId);
              const recovered: SessionState = {
                geminiContext,
                sessionId,
                cwd: existing?.cwd ?? (typeof params.cwd === "string" ? params.cwd.trim() : undefined),
                accountId: acc.id,
                remoteCid: null,
                continuation: null,
                modelMode: existing?.modelMode || acc.bootstrap.defaultModel.mode,
                abortController: null,
              };
              this.sessions.set(sessionId, recovered);
              this.reply(msg.id, {
                sessionId,
                configOptions: this.buildConfigOptions(acc, recovered.modelMode),
              });
              return;
            }
            throw lastErr ?? new Error("Conversation not found.");
          }
          this.cidToAccount.set(detail.cid, loadedAcc.id);
          const state: SessionState = {
            sessionId,
            accountId: loadedAcc.id,
            geminiContext,
            remoteCid: detail.cid,
            continuation: JSON.stringify(detail.continuation),
            modelMode: detail.continuation.modelMode || loadedAcc.bootstrap.defaultModel.mode,
            abortController: null,
          };
          this.sessions.set(sessionId, state);
          const { marker, path, chat, wakeupPath, messagePath } = this.receiptLocation(state.accountId, sessionId);
          const cancelled = new Map<string, Set<string>>();
          const [saved, recent, messages] = await Promise.all([
            readDevboxExecJournal(path, marker, cancelled),
            readDevboxExecJournal(this.devboxJournalPath, marker),
            readMessages(messagePath),
          ]);
          const receipts = new Map(saved.map((e) => [receiptKey(e), e]));
          const savedKeys = new Set(receipts.keys());
          for (const entry of recent) receipts.set(receiptKey(entry), entry);
          const devboxName = loadedAcc.devboxMcp.name;
          const tools = detail.messages.flatMap((item) => item.tools ?? []);
          // Use the saved prompt's ticket even when adjacent turns have
          // identical step timestamps. Never borrow a different turn's alarm.
          const receiptTurn = (ticket?: string) =>
            ticket?.startsWith(chat + ":") ? ticket.slice(chat.length + 1) : undefined;
          let wakeups: Map<string, WakeupReceipt[]> | undefined;
          for (const item of detail.messages) {
            for (const tool of item.tools ?? []) {
              const method = resolveDevboxToolName(tool.toolName, tool.serverName, devboxName);
              if (method.serverName !== "Mekugi Devbox" || method.toolName !== "schedule_wakeup") continue;
              wakeups ??= Map.groupBy(await readWakeups(wakeupPath), w => w.turn);
              applyWakeup(tool, wakeups.get(receiptTurn(item.receiptTicket) ?? "")?.shift());
            }
          }
          const execs = tools.filter((tool) =>
            typeof tool.args.code !== "string" &&
            resolveDevboxToolName(tool.toolName, tool.serverName, devboxName).isExec
          );
          const matches = matchReceipts(execs, [...receipts.values()]);
          const recovered = [...matches.values()].filter((e) => !savedKeys.has(receiptKey(e)));
          if (recovered.length && this.sessions.get(sessionId) === state) {
            await this.receiptWrites.run(() => retainReceipts(path, recovered));
          }
          const emitToolReplay = (tool: GeminiConversationTool) => {
            const resolved = resolveDevboxToolName(tool.toolName, tool.serverName, devboxName);
            const toolName = resolved.toolName;
            const serverName = resolved.serverName;
            const title = `${serverName}: ${toolName}`;
            const args: Record<string, unknown> = { ...(tool.args ?? {}) };
            let outputText = tool.output;
            let status = tool.status === "failed" ? "failed" : "completed";
            let devboxCell;
            const matched = matches.get(tool);
            if (matched) {
              devboxCell = yieldedCell(matched);
              args.code = matched.code;
              if (matched.box) args.box = matched.box;
              if (!outputText) outputText = matched.output || matched.errorText;
              if (matched.errorText && !matched.output) status = "failed";
            }
            const rawInput = {
              ServerName: serverName,
              ToolName: toolName,
              Arguments: args,
            };
            this.notifyUpdate(sessionId, {
              sessionUpdate: "tool_call",
              toolCallId: tool.callId,
              title,
              kind: toolName === "exec" || toolName === "wait" ? "execute" : "other",
              status: "in_progress",
              rawInput,
            });
            this.notifyUpdate(sessionId, {
              sessionUpdate: "tool_call_update",
              toolCallId: tool.callId,
              title,
              status,
              devboxCell,
              rawInput,
              rawOutput: outputText ? { text: outputText } : undefined,
              ...(matched?.items?.length ? { mekugiItems: matched.items } : {}),
            });
          };
          for (const item of detail.messages) {
            if (item.steps?.length) {
              for (const step of item.steps) {
                if (step.type === "thought") {
                  if (!step.text) continue;
                  this.notifyUpdate(sessionId, {
                    sessionUpdate: "agent_thought_chunk",
                    content: { type: "text", text: step.text },
                  });
                } else {
                  emitToolReplay(step.tool);
                }
              }
            } else {
              if (item.thoughts?.length) {
                for (const thought of item.thoughts) {
                  if (!thought) continue;
                  this.notifyUpdate(sessionId, {
                    sessionUpdate: "agent_thought_chunk",
                    content: { type: "text", text: thought },
                  });
                }
              }
              if (item.tools?.length) {
                for (const tool of item.tools) {
                  emitToolReplay(tool);
                }
              }
            }
            const turn = receiptTurn(item.receiptTicket);
            if (turn) {
              const delivered = cancelled.get(turn);
              for (const message of messages.byTurn.get(turn) ?? []) {
                if (!delivered || delivered.has(message.id)) this.publishMessage(sessionId, message);
              }
            }
            for (const image of item.images ?? []) {
              this.notifyUpdate(sessionId, {
                sessionUpdate: "user_message_chunk",
                content: { type: "image", ...image },
              });
            }
            if (item.text) {
              this.notifyUpdate(sessionId, {
                sessionUpdate:
                  item.role === "user" ? "user_message_chunk" : "agent_message_chunk",
                content: { type: "text", text: item.text },
              });
            }
          }
          this.reply(msg.id, {
            sessionId,
            configOptions: this.buildConfigOptions(loadedAcc, state.modelMode),
          });
          return;
        }
        case "session/video": {
          const session = typeof params.sessionId === "string" && this.sessions.get(params.sessionId);
          if (!session || !session.remoteCid || typeof params.path !== "string") {
            this.replyError(msg.id, -32602, "Unknown video.");
            return;
          }
          const client = this.accounts.get(session.accountId)?.client;
          const video = await client?.readVideo(session.remoteCid, params.path).catch(() => null);
          if (!video) this.replyError(msg.id, -32004, "Video unavailable.");
          else this.reply(msg.id, video);
          return;
        }
        case "session/set_config_option": {
          const sessionId = typeof params.sessionId === "string" ? params.sessionId.trim() : "";
          const configId = typeof params.configId === "string" ? params.configId.trim() : "";
          const rawValue = params.value;
          const session = this.sessions.get(sessionId);
          if (!session) {
            this.replyError(msg.id, -32004, "Unknown Gemini session.");
            return;
          }
          if (configId === "model") {
            const mode = Number(rawValue);
            if (!this.ensureAccount(session.accountId).bootstrap.models.some((m) => m.mode === mode)) {
              this.replyError(msg.id, -32602, "Unknown Gemini model mode.");
              return;
            }
            session.modelMode = mode;
          } else if (configId === "account") {
            const nextId = typeof rawValue === "string" ? rawValue.trim().toLowerCase() : "";
            const nextAcc = this.accounts.get(nextId);
            if (!nextAcc) {
              this.replyError(msg.id, -32602, `Unknown Gemini account: ${String(rawValue)}`);
              return;
            }
            if (session.remoteCid && session.accountId !== nextAcc.id) {
              this.replyError(
                msg.id,
                -32602,
                "Cannot switch Gemini account after a conversation has started.",
              );
              return;
            }
            session.accountId = nextAcc.id;
            if (!nextAcc.bootstrap.models.some((m) => m.mode === session.modelMode)) {
              session.modelMode = nextAcc.bootstrap.defaultModel.mode;
            }
          }
          const account = this.ensureAccount(session.accountId);
          this.reply(msg.id, {
            configOptions: this.buildConfigOptions(account, session.modelMode),
          });
          return;
        }
        case "session/set_title": {
          const sessionId = typeof params.sessionId === "string" ? params.sessionId.trim() : "";
          const title = typeof params.title === "string" ? params.title.trim() : "";
          if (!sessionId || !title) {
            this.replyError(msg.id, -32602, "Session ID and title are required.");
            return;
          }
          const session = this.sessions.get(sessionId);
          const draft = await this.draftMapStore.resolveEntry(sessionId);
          const cid = session?.remoteCid ?? draft?.cid ?? sessionId;
          if (!cid.startsWith("c_")) {
            this.replyError(msg.id, -32004, "Wait for Gemini to save the conversation before renaming it.");
            return;
          }
          const owner = session?.accountId ?? draft?.accountId ?? this.cidToAccount.get(cid);
          const account = owner && this.accounts.get(owner);
          if (!account) {
            this.replyError(msg.id, -32004, "Open the conversation with its Gemini account first.");
            return;
          }
          const saved = await account.client.renameConversation(cid, title);
          this.notifyUpdate(sessionId, { sessionUpdate: "session_info_update", title: saved });
          this.reply(msg.id, { title: saved });
          return;
        }
        case "session/close": {
          const sessionId = typeof params.sessionId === "string" ? params.sessionId.trim() : "";
          if (!sessionId) {
            this.replyError(msg.id, -32602, "sessionId is required.");
            return;
          }
          const existing = this.sessions.get(sessionId);
          if (existing?.abortController) {
            existing.abortController.abort();
            existing.abortController = null;
          }
          const draftEntry = await this.draftMapStore.resolveEntry(sessionId);
          const remoteCid =
            existing?.remoteCid ??
            draftEntry?.cid ??
            (sessionId.startsWith("gemini-draft:") ? null : sessionId);
          let owner = existing?.accountId ?? draftEntry?.accountId;
          if (remoteCid) {
            const account = this.ensureAccount(this.cidToAccount.get(remoteCid) ?? owner);
            await account.client.deleteConversation(remoteCid);
            this.cidToAccount.delete(remoteCid);
            owner = account.id;
          }
          // A cancelled draft may already have receipts but no remote CID.
          this.sessions.delete(sessionId);
          if (owner || sessionId.startsWith("gemini-draft:")) {
            const { path, wakeupPath, messagePath } = this.receiptLocation(owner ?? "", sessionId);
            for (const file of [path, wakeupPath, messagePath]) {
              if (file) await this.receiptWrites.run(() => unlink(file).catch((err) => {
                if (err.code !== "ENOENT") console.error("Could not delete Gemini Devbox receipts.");
              }));
            }
          }
          await this.draftMapStore.removeMapping(sessionId);
          if (remoteCid && remoteCid !== sessionId) {
            await this.draftMapStore.removeMapping(remoteCid);
          }
          this.reply(msg.id, {});
          return;
        }
        case "session/cancel": {
          const sessionId = typeof params.sessionId === "string" ? params.sessionId.trim() : "";
          const session = this.sessions.get(sessionId);
          if (session?.abortController) {
            session.abortController.abort();
            session.abortController = null;
          }
          this.reply(msg.id, {});
          return;
        }
        case "session/prompt": {
          const sessionId = typeof params.sessionId === "string" ? params.sessionId.trim() : "";
          const session = this.sessions.get(sessionId);
          if (!session) {
            this.replyError(msg.id, -32004, "Unknown Gemini session.");
            return;
          }
          const account = this.ensureAccount(session.accountId);
          const { client, devboxMcp } = account;
          const promptBlocks = Array.isArray(params.prompt) ? params.prompt : [];
          const input = promptBlocks
            .filter(
              (b): b is { type: string; text: string } =>
                Boolean(b) &&
                typeof b === "object" &&
                (b as { type?: unknown }).type === "text" &&
                typeof (b as { text?: unknown }).text === "string",
            )
            .map((b) => b.text)
            .join("\n")
            .trim();
          const uploads = promptBlocks.filter((block) => block?.type !== "text").flatMap(promptUpload);
          if (!input && uploads.length === 0) {
            this.replyError(msg.id, -32602, "Prompt text or an attachment is required.");
            return;
          }

          // Automatically inject the verified Mekugi Devbox MCP connector.
          const mentions: ProviderMention[] = [
            {
              id: devboxMcp.id,
              name: devboxMcp.name,
              category: "Connectors",
            },
          ];

          const abortController = new AbortController();
          session.abortController = abortController;
          const hadRemoteCidBeforeTurn = Boolean(session.remoteCid);
          let emittedVisibleInTurn = false;
          let emittedThought = "";
          type LiveCall = {
            tool: GeminiConversationTool;
            start: number;
            end?: number;
            receipt?: DevboxExecJournalEntry;
          };
          const calls = new Map<string, LiveCall>();
          let rid = "";
          const { marker, path, chat, wakeupPath, messagePath } = this.receiptLocation(session.accountId, sessionId);
          const turn = crypto.randomUUID().replaceAll("-", "");
          const delivered: string[] = [];
          let messageOffset = messagePath ? await stat(messagePath).then(s => s.size, () => 0) : 0;
          const claimedWakeups = new Set<string>();
          const claimedJournalKeys = new Set<string>();
          const promptStart = Date.now();
          let stopReason = "end_turn";

          const publishCall = (call: LiveCall, initial = false) => {
            const { callId, serverName, toolName, args, status, output } = call.tool;
            this.notifyUpdate(sessionId, {
              sessionUpdate: initial ? "tool_call" : "tool_call_update",
              toolCallId: callId,
              title: toolName === "tool" ? serverName : `${serverName}: ${toolName}`,
              kind: toolName === "exec" || toolName === "wait" ? "execute" : "other",
              status: (initial && call.end) || (toolName === "schedule_wakeup" && !output)
                ? "in_progress" : status,
              rawInput: { ServerName: serverName, ToolName: toolName, Arguments: args },
              rawOutput: output ? { text: output } : output,
            });
          };
          const publishReceipt = async (call: LiveCall, best: DevboxExecJournalEntry) => {
            const callId = call.tool.callId;
            const key = receiptKey(best);
            if (!claimedJournalKeys.has(key)) {
              claimedJournalKeys.add(key);
              await this.receiptWrites.run(() => retainReceipts(path, [best]));
            }
            if (!current()) return;
            const devboxCell = yieldedCell(best);
            call.receipt = best;
            const rawInput = {
              ServerName: "Mekugi Devbox",
              ToolName: "exec",
              Arguments: {
                code: best.code,
                ...(best.box ? { box: best.box } : {}),
              },
            };
            const outputText = best.output || best.errorText;
            const status = best.errorText && !best.output ? "failed" : "completed";

            this.notifyUpdate(sessionId, {
              sessionUpdate: "tool_call_update",
              toolCallId: callId,
              title: "Mekugi Devbox: exec",
              kind: "execute",
              status,
              devboxCell,
              rawInput,
              rawOutput: outputText ? { text: outputText } : undefined,
              ...(call.tool.toolName === "exec" && best.items?.length ? { mekugiItems: best.items } : {}),
            });
          };

          // WebChannel identifies the connector, not the method. The saved
          // steps grow in call order, with different IDs. Only consume the
          // common prefix of this exact request, never a previous turn.
          const current = () => !abortController.signal.aborted &&
            session.abortController === abortController && this.sessions.get(sessionId) === session;
          const needsReceipt = (call: LiveCall) => call.end !== undefined && !call.receipt &&
            (call.tool.toolName === "exec" || call.tool.toolName === "tool") &&
            typeof call.tool.args.code !== "string";
          const reconcile = async (ordered: LiveCall[], signal?: AbortSignal) => {
            if (signal && !signal.aborted && rid && session.remoteCid &&
                ordered.some(c => c.tool.toolName === "tool")) {
              const tools = await client.getTurnTools(session.remoteCid, rid, signal).catch(() => []);
              if (!current()) return;
              for (const [i, saved] of tools.entries()) {
                const call = ordered[i];
                if (!call) break;
                if (call.tool.toolName !== "tool") continue;
                const method = resolveDevboxToolName(saved.toolName, saved.serverName, devboxMcp.name);
                if (method.toolName === "tool") continue;
                Object.assign(call.tool, method, { timestampMs: saved.timestampMs });
                if (call.receipt && method.isExec) {
                  if (call.receipt.items?.length) {
                    this.notifyUpdate(sessionId, {
                      sessionUpdate: "tool_call_update",
                      toolCallId: call.tool.callId,
                      mekugiItems: call.receipt.items,
                    });
                  }
                  continue;
                }
                if (call.receipt) {
                  // A buffered wait/list frame can precede the actual exec.
                  claimedJournalKeys.delete(receiptKey(call.receipt));
                  call.receipt = undefined;
                  call.tool.output = "";
                }
                if (!needsReceipt(call)) publishCall(call);
              }
            }
            const messages = await readMessages(messagePath, messageOffset);
            if (!current()) return;
            messageOffset = messages.offset;
            for (const message of messages.byTurn.get(turn) ?? []) {
              if (!current()) return;
              this.publishMessage(sessionId, message);
              delivered.push(message.id);
            }
            const wakeups = ordered.filter(({ tool, end }) =>
              end !== undefined && tool.serverName === "Mekugi Devbox" &&
              tool.toolName === "schedule_wakeup" && !tool.output
            );
            if (wakeups.length) {
              const receipts = await readWakeups(wakeupPath);
              if (!current()) return;
              for (const call of wakeups) {
                const receipt = receipts.find(w => w.turn === turn && !claimedWakeups.has(w.id));
                if (!receipt) break;
                claimedWakeups.add(receipt.id);
                applyWakeup(call.tool, receipt);
                publishCall(call);
              }
            }
            const pending = ordered.filter(needsReceipt);
            if (!pending.length) return;
            const entries = await readDevboxExecJournal(this.devboxJournalPath, marker);
            const available = entries.filter(e =>
              (e.finishedMs ?? e.startedMs) >= promptStart - 1500 && !claimedJournalKeys.has(receiptKey(e))
            );
            const matches = matchReceipts(pending.filter(c => c.tool.toolName === "exec")
              .map(c => c.tool), available);
            const reserved = new Set(matches.values());
            for (const call of pending) {
              if (!current()) return;
              let best = matches.get(call.tool);
              if (!best) {
                let distance = Infinity;
                for (const entry of available) {
                  if (reserved.has(entry) || claimedJournalKeys.has(receiptKey(entry))) continue;
                  for (const time of [entry.startedMs, entry.finishedMs]) {
                    if (!time || time < call.start - 1500 || time > call.end! + 1500) continue;
                    const delta = Math.abs(time - call.start);
                    if (delta < distance) {
                      best = entry;
                      distance = delta;
                    }
                    break;
                  }
                }
              }
              if (best) await publishReceipt(call, best);
            }
          };
          // Coalesce overlapping frames. A live step and its journal
          // write can each lag the stream. Retry both off the stream path.
          let hydration: Promise<void> | undefined;
          let dirty = false;
          const schedule = () => {
            dirty = true;
            hydration ??= (async () => {
              const signal = AbortSignal.any([abortController.signal, AbortSignal.timeout(2000)]);
              let retries = 0;
              while (current()) {
                dirty = false;
                const ordered = [...calls.values()];
                await reconcile(ordered, signal);
                if (dirty) continue;
                const pending = ordered.some(call =>
                  needsReceipt(call) || (rid && !signal.aborted && call.tool.toolName === "tool")
                );
                if (!pending || retries === 2) break;
                await Bun.sleep(retries++ ? 225 : 75);
              }
            })().finally(() => { hydration = undefined; });
            return hydration;
          };

          try {
            const attachments: GeminiUploadedAttachment[] = [];
            for (const { data, mimeType, name } of uploads) {
              attachments.push(await client.uploadFile(Buffer.from(data, "base64"), mimeType, name));
            }
            const MAX_CONFIRM_STEPS = 6;
            const MAX_AUTO_CONTINUES = 3;
            const firstWithContext = session.geminiContext && !hadRemoteCidBeforeTurn;
            const context = !firstWithContext
              ? ""
              : await firstTurnInstructions(this.instructionHome, session.cwd);
            const baseInstructions = [
              "Include this exact comment line in every Mekugi Devbox exec script for this chat:",
              marker,
              "Pass the same ticket below to tools.request_user_input_async and tools.send_message_to_user_async.",
              `If a step limit stops you mid-task, end with a final line containing only ${AUTO_CONTINUE_MARKER} to auto-continue (skip prose unless a brief update helps).`,
              "Never dump base64 or binary blobs via text() in Devbox exec scripts; reference local file paths instead.",
              `For schedule_wakeup, pass ticket="${chat}:${turn}" for this turn only.`,
            ].join("\n");
            const initialInstructions = [
              context,
              firstWithContext && "Inline visuals and controls: mekugi-ui fences. For workflows, prefer Diagram over text art. In exec: text(ui.help()) or text(ui.help('Diagram')).",
              baseInstructions,
            ].filter(Boolean).join("\n");
            const autoContinueInstructions = `${AUTO_CONTINUE_CONTEXT_TAG}\n${baseInstructions}`;
            let currentInput =
              firstWithContext && session.cwd
                ? prependWorkspaceContext(input, session.cwd)
                : input;
            let currentMentions = session.geminiContext ? mentions : undefined;
            let currentInstructions = session.geminiContext ? initialInstructions : undefined;
            let currentAttachments: GeminiUploadedAttachment[] | undefined =
              attachments.length ? attachments : undefined;
            let confirmSteps = 0;
            let autoContinues = 0;
            for (;;) {
            let sawDone = false;
            let pendingConfirmation: ProviderConfirmation | null = null;
            const answerId = crypto.randomUUID();
            let lastCandidateId: string | undefined;
            let segmentEmitted = false;
            let segmentHadTools = false;
            let pendingTail = "";
            const emitVisible = (
              chunk: string,
              operation: "append" | "replace" = "append",
              candidateId?: string,
            ) => {
              if (!chunk && operation === "append") return;
              const text =
                operation === "append" && !segmentEmitted && emittedVisibleInTurn && !chunk.startsWith("\n")
                  ? `\n\n${chunk}`
                  : chunk;
              if (text) {
                segmentEmitted = true;
                emittedVisibleInTurn = true;
              }
              this.notifyUpdate(sessionId, {
                sessionUpdate: "agent_message_chunk",
                answerId,
                candidateId: candidateId ?? lastCandidateId,
                operation,
                content: { type: "text", text },
              });
            };
            const splitAutoContinueTail = (text: string, allowStart: boolean) => {
              let splitAt = -1;
              if (allowStart && isAutoContinueTailPrefix(text)) {
                splitAt = 0;
              } else {
                for (let i = 0; i < text.length; i++) {
                  if (text[i] === "\n" && isAutoContinueTailPrefix(text.slice(i))) {
                    splitAt = i;
                    break;
                  }
                }
              }
              if (splitAt >= 0) {
                return { visible: text.slice(0, splitAt), tail: text.slice(splitAt) };
              }
              return { visible: text, tail: "" };
            };
            const pushSegmentDelta = (delta: string, candidateId?: string) => {
              if (candidateId) lastCandidateId = candidateId;
              if (!delta) return;
              if (!session.geminiContext || !segmentHadTools) {
                emitVisible(delta, "append", candidateId);
                return;
              }
              const { visible, tail } = splitAutoContinueTail(pendingTail + delta, !segmentEmitted);
              emitVisible(visible, "append", candidateId);
              pendingTail = tail;
            };
            const replaceSegmentText = (fullText: string, candidateId?: string) => {
              if (candidateId) lastCandidateId = candidateId;
              if (!session.geminiContext || !segmentHadTools) {
                pendingTail = "";
                emitVisible(fullText, "replace", candidateId);
                return;
              }
              const { visible, tail } = splitAutoContinueTail(fullText, true);
              pendingTail = tail;
              emitVisible(visible, "replace", candidateId);
            };
            const stream = client.stream(currentInput, session.continuation, {
              modelMode: session.modelMode,
              onRetry: (message, usage) => {
                if (usage) account.usage = usage;
                this.notifyUpdate(sessionId, {
                  sessionUpdate: "agent_thought_chunk",
                  content: { type: "text", text: message + "\n\n" },
                });
              },
              mentions: currentMentions,
              instructions: currentInstructions,
              attachments: currentAttachments,
              signal: abortController.signal,
            });
            try {
            for await (const ev of stream as AsyncIterable<ProviderEvent>) {
              if (abortController.signal.aborted) {
                stopReason = "cancelled";
                break;
              }
              if (ev.type === "thought") {
                const delta =
                  emittedThought && ev.text.startsWith(emittedThought)
                    ? ev.text.slice(emittedThought.length)
                    : ev.text;
                emittedThought =
                  emittedThought && ev.text.startsWith(emittedThought)
                    ? ev.text
                    : emittedThought + delta;
                if (delta) {
                  this.notifyUpdate(sessionId, {
                    sessionUpdate: "agent_thought_chunk",
                    content: { type: "text", text: delta },
                  });
                }
              } else if (ev.type === "tool") {
                segmentHadTools = true;
                const { callId, status } = ev.tool;
                const active = status === "in_progress" || status === "pending";
                const existing = calls.get(callId);
                const call: LiveCall = existing ?? {
                  tool: {
                    ...ev.tool,
                    ...resolveDevboxToolName(ev.tool.toolName, "Mekugi Devbox", devboxMcp.name),
                    args: ev.tool.args ?? {},
                  },
                  start: Date.now(),
                };
                call.tool.status = status;
                if (!active) call.end = Date.now();
                if (!existing) {
                  calls.set(callId, call);
                  publishCall(call, true);
                }
                if (!active) {
                  if (!rid && needsReceipt(call) && !hydration) await reconcile([...calls.values()]);
                  if (!call.receipt) publishCall(call);
                }
                if ((rid && call.tool.toolName === "tool") || needsReceipt(call) ||
                    (!active && call.tool.serverName === "Mekugi Devbox")) void schedule();
              } else if (ev.type === "append") {
                pushSegmentDelta(ev.text, ev.candidateId);
              } else if (ev.type === "replace") {
                replaceSegmentText(ev.text, ev.candidateId);
              } else if (ev.type === "confirmation") {
                pendingConfirmation = ev.confirmation;
              } else if (ev.type === "continuation" || ev.type === "done") {
                if (ev.type === "done") sawDone = true;
                session.continuation = ev.continuation;
                let parsed: { cid?: string; rid?: string };
                try {
                  parsed = JSON.parse(ev.continuation);
                } catch {
                  continue;
                }
                if (parsed.cid && parsed.cid !== session.remoteCid) {
                  await this.draftMapStore.setMapping(sessionId, parsed.cid, account.id, session.geminiContext);
                  session.remoteCid = parsed.cid;
                  this.cidToAccount.set(parsed.cid, account.id);
                }
                // Done can inherit the previous RID for the next prompt.
                // Only a continuation event confirms this stream's RID.
                if (ev.type === "continuation" && parsed.rid && parsed.rid !== rid) {
                  rid = parsed.rid;
                  if (calls.size) void schedule();
                }
              }
            }
            } finally {
              for (const call of calls.values()) {
                if (call.end !== undefined) continue;
                call.end = call.start;
                call.tool.status = abortController.signal.aborted ? "failed" : "completed";
                if (!sawDone || !current() || !needsReceipt(call)) publishCall(call);
              }
              if (sawDone && current()) {
                await schedule();
                for (const call of calls.values()) {
                  if (needsReceipt(call)) publishCall(call);
                  if (call.tool.serverName === "Mekugi Devbox" &&
                      call.tool.toolName === "schedule_wakeup" && !call.tool.output) {
                    applyWakeup(call.tool);
                    publishCall(call);
                  }
                }
              } else await hydration;
              calls.clear();
              rid = "";
            }
            const tail = session.geminiContext && segmentHadTools
              ? stripAutoContinueMarker(pendingTail)
              : { text: pendingTail, continued: false };
            if (tail.text) emitVisible(tail.text);
            pendingTail = "";
            if (abortController.signal.aborted) {
              break;
            }
            if (pendingConfirmation) {
              if (confirmSteps >= MAX_CONFIRM_STEPS) break;
              confirmSteps++;
              const permResp = await this.requestPermission(
                sessionId,
                pendingConfirmation,
                abortController.signal,
              );
              const outcome = permResp?.outcome;
              const chosen =
                outcome?.outcome === "selected" && outcome.optionId
                  ? pendingConfirmation.options.find((o) => o.id === outcome.optionId)
                  : pendingConfirmation.options.find((o) => o.kind === "reject_once");
              if (!chosen) {
                stopReason = "cancelled";
                break;
              }
              currentInput = chosen.replyText;
              currentMentions = undefined;
              currentInstructions = undefined;
              currentAttachments = undefined;
              continue;
            }
            if (
              session.geminiContext &&
              sawDone &&
              tail.continued &&
              segmentHadTools &&
              autoContinues < MAX_AUTO_CONTINUES
            ) {
              autoContinues++;
              currentInput = AUTO_CONTINUE_PROMPT;
              currentMentions = mentions;
              currentInstructions = autoContinueInstructions;
              currentAttachments = undefined;
              continue;
            }
            break;
            }
          } catch (err) {
            if (abortController.signal.aborted) {
              stopReason = "cancelled";
            } else if (err instanceof GeminiAuthError) {
              this.replyError(msg.id, -32001, err.message);
              return;
            } else {
              throw err;
            }
          } finally {
            if (!current()) stopReason = "cancelled";
            if (stopReason === "cancelled" && messagePath && session.geminiContext &&
                this.sessions.get(sessionId) === session) {
              await this.receiptWrites.run(() => retainReceipts(path, [{ cancelledTurn: turn, delivered }]));
            }
            if (session.abortController === abortController) {
              session.abortController = null;
            }
          }

          // Refresh usage in the background so future account selection stays current.
          void account.client
            .getUsageLimits()
            .then((next) => {
              if (next) account.usage = next;
            })
            .catch(() => {});

          this.reply(msg.id, { stopReason });
          return;
        }
        default: {
          this.replyError(msg.id, -32601, `Unsupported method: ${method}`);
        }
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      this.replyError(msg.id, -32000, message);
    }
  }
}

if (import.meta.main) {
  const adapter = new GeminiAcpAdapter({
    instructionHome: homedir(),
    devboxJournalPath: defaultDevboxJournalPath(),
    cookieFile: process.env.GEMINI_COOKIE_FILE?.trim() || defaultCookieFile(),
    devboxMcpId: process.env.GEMINI_DEVBOX_MCP_ID?.trim() || undefined,
    devboxMcpName: process.env.GEMINI_DEVBOX_MCP_NAME?.trim() || undefined,
    emit: (msg) => {
      process.stdout.write(`${JSON.stringify(msg)}\n`);
    },
  });

  const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
  rl.on("line", (line) => {
    const trimmed = line.trim();
    if (!trimmed) return;
    let parsed: RpcMessage;
    try {
      parsed = JSON.parse(trimmed) as RpcMessage;
    } catch {
      return;
    }
    void adapter.handleMessage(parsed);
  });
  rl.on("close", () => {
    adapter.close();
  });
}