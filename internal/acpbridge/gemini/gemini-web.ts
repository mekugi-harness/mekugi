import { createHash } from "node:crypto";
import { setTimeout as sleep } from "node:timers/promises";
import {
  StaleContinuation,
  type Provider,
  type ProviderConfirmation,
  type ProviderConfirmationOption,
  type ProviderEvent,
  type ProviderMention,
} from "./provider";
import { GoogleCookieJar, type CookieState } from "./gemini-cookies";

export type GeminiEndpoints = {
  geminiOrigin: string;
  processSessionUrl: string;
  speechUrl: string;
  rotatePageUrl: string;
  rotateCookiesUrl: string;
  uploadUrl: string;
};

const DEFAULT_ENDPOINTS: GeminiEndpoints = {
  geminiOrigin: "https://gemini.google.com",
  speechUrl: "https://speechs3proto2-pa.clients6.google.com/s3web/prod/streaming/channel",
  processSessionUrl: "https://geminiweb-pa.clients6.google.com/v1/processSession",
  rotatePageUrl:
    "https://accounts.google.com/RotateCookiesPage?og_pid=658&rot=3&origin=https%3A%2F%2Fgemini.google.com&exp_id=0",
  rotateCookiesUrl: "https://accounts.google.com/RotateCookies",
  uploadUrl: "https://push.clients6.google.com/upload/",
};

export type GeminiUploadedAttachment = {
  name: string;
  blobId: string;
  mimeType: string;
};

const UPLOAD_PUSH_ID = "feeds/mcudyrk2a4khkz";

const CHROME_UA =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36";
const GENERIC_BACKEND_REJECTION_RE =
  /^(?:I encountered an error doing what you asked\. Could you try again\?|I'm having a hard time fulfilling your request\. Can I help you with something else instead\?|I seem to be encountering an error\. Can I try something else for you\?)$/i;
const SESSION_CONTEXT_START =
  "\n\n<mekugi-session-context>\nStanding instructions already loaded for this session. Do not repeat them in your reply.\n\n";
const SESSION_CONTEXT_END = "\n</mekugi-session-context>";
export const AUTO_CONTINUE_MARKER = "[mekugi:continue]";
export const AUTO_CONTINUE_PROMPT = "Continue.";
export const AUTO_CONTINUE_CONTEXT_TAG = "[mekugi:auto-continue]";
const CLIENT_FEATURES = [4, 33, 22, 5, 6, 8, 16, 19, 20, 38, 41, 43, 52];
const HOST_TIMEZONE = Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
const GRAPHQL_LIST_CONVERSATIONS_SIGNATURE = "2/rBkzGjB6qy5rfbeDYKSDRzIhryTVO6zb7ACzjCRKEtQ=";
const GRAPHQL_USAGE_LIMITS_SIGNATURE = "2/5lDNmBrHIZkSoin7wYb4bP/STTnKMgWgTsrorauoKeg=";

export type GeminiUsageWindow = {
  usedPercent: number;
  remainingPercent: number;
  resetsAt?: string;
};

export type GeminiUsageLimits = {
  fiveHour?: GeminiUsageWindow;
  weekly?: GeminiUsageWindow;
  useOverageAiCredits?: boolean;
  fetchedAt: number;
};

export type GeminiModel = {
  hash: string;
  mode: number;
  displayName: string;
  description: string;
  variant: string;
  isDefault: boolean;
};

export type GeminiConversationSummary = {
  cid: string;
  title: string;
  updated: number;
  rcid: string;
  pinned?: boolean;
  running?: boolean;
  alert?: boolean;
  unread?: boolean;
};

export type GeminiMention = {
  id: string;
  name: string;
  insertText: string;
  description?: string;
  category: string;
  iconUrl?: string;
};

export class GeminiAuthError extends Error {
  constructor(message = "Gemini Web session expired. Re-import Google cookies.") {
    super(message);
    this.name = "GeminiAuthError";
  }
}

export class ConversationGoneError extends Error {
  constructor(message = "Conversation no longer exists.") {
    super(message);
    this.name = "ConversationGoneError";
  }
}

class GeminiRetry extends Error {
  constructor(message: string, readonly retryAt?: number) {
    super(message);
  }
}

function retryAfter(response: Response): number | undefined {
  const value = response.headers.get("retry-after")?.trim();
  if (!value) return;
  return /^\d+$/.test(value) ? Date.now() + Number(value) * 1000 : Date.parse(value);
}

function noticeReset(notice?: string): number | undefined {
  const match = notice?.match(/\bin\s+(\d+)\s*(seconds?|secs?|minutes?|mins?|hours?|hrs?)\b/i);
  if (!match) return;
  const unit = match[2]![0]!.toLowerCase();
  const seconds = Number(match[1]) * (unit === "h" ? 3600 : unit === "m" ? 60 : 1);
  if (seconds > 0 && seconds <= 7 * 86400) return Date.now() + seconds * 1000;
}

function exhaustedUntil(usage: GeminiUsageLimits | null): number {
  let until = 0;
  for (const window of [usage?.fiveHour, usage?.weekly]) {
    if (window?.remainingPercent === 0 && window.resetsAt) {
      const reset = Date.parse(window.resetsAt);
      if (reset > until) until = reset;
    }
  }
  return until;
}

export class GeminiRpcError extends Error {
  readonly rpcId: string;
  readonly code: number;
  readonly isAuthError: boolean;
  constructor(rpcId: string, code: number) {
    super(`Gemini Web RPC ${rpcId} failed (code ${code}).`);
    this.name = "GeminiRpcError";
    this.rpcId = rpcId;
    this.code = code;
    this.isAuthError = code === 7 || code === 16;
  }
}

function safeHttpsUrl(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  try {
    return new URL(value).protocol === "https:" ? value : undefined;
  } catch {
    return undefined;
  }
}

export function parseMentionableTools(payload: unknown): GeminiMention[] {
  if (!Array.isArray(payload)) return [];
  const enabled = Array.isArray(payload[0]) ? payload[0] : [];
  const out: GeminiMention[] = [];
  for (const row of enabled) {
    if (!Array.isArray(row)) continue;
    const identity = Array.isArray(row[0]) ? row[0] : [];
    const toolName = typeof identity[0] === "string" ? identity[0].trim() : "";
    const displayName = typeof row[1] === "string" ? row[1].trim() : "";
    if (!displayName) continue;
    const description = typeof row[4] === "string" && row[4].trim() ? row[4].trim() : undefined;
    const iconUrl = safeHttpsUrl(row[3]) ?? safeHttpsUrl(row[2]);
    out.push({
      id: toolName || `tool:${displayName.toLowerCase()}`,
      name: displayName,
      insertText: displayName,
      description,
      category: "Connectors",
      iconUrl,
    });
  }
  return out;
}

export function parseCustomMcpServers(payload: unknown): GeminiMention[] {
  if (!Array.isArray(payload)) return [];
  const rows = Array.isArray(payload[0]) ? payload[0] : [];
  const out: GeminiMention[] = [];
  for (const row of rows) {
    if (!Array.isArray(row)) continue;
    const state = Array.isArray(row[6]) ? row[6] : null;
    if (state && typeof state[0] === "number" && state[0] !== 1) continue;
    const extId = typeof row[0] === "string" ? row[0].trim() : "";
    const displayName = typeof row[2] === "string" ? row[2].trim() : "";
    if (!displayName) continue;
    const description = typeof row[3] === "string" && row[3].trim() ? row[3].trim() : undefined;
    const iconUrl = safeHttpsUrl(row[4]);
    out.push({
      id: extId ? `custom_mcp__${extId}` : `custom_mcp__${displayName.toLowerCase()}`,
      name: displayName,
      insertText: displayName,
      description,
      category: "Connectors",
      iconUrl,
    });
  }
  return out;
}

export function parseManagedSkills(payload: unknown): GeminiMention[] {
  if (!Array.isArray(payload)) return [];
  const rows = Array.isArray(payload[0]) ? payload[0] : [];
  const out: GeminiMention[] = [];
  for (const row of rows) {
    if (!Array.isArray(row)) continue;
    if (row[4] === false || row[4] === 0) continue;
    const skillId = typeof row[0] === "string" ? row[0].trim() : "";
    const displayName = typeof row[1] === "string" ? row[1].trim() : "";
    if (!displayName) continue;
    const description = typeof row[2] === "string" && row[2].trim() ? row[2].trim() : undefined;
    out.push({
      id: skillId ? `skill:${skillId}` : `skill:${displayName.toLowerCase()}`,
      name: displayName,
      insertText: displayName,
      description,
      category: "Skills",
    });
  }
  return out;
}

export type GeminiConversationTool = {
  callId: string;
  toolName: string;
  serverName?: string;
  args: Record<string, unknown>;
  output?: string;
  timestampMs?: number;
  status: "pending" | "in_progress" | "completed" | "failed";
};

export type GeminiConversationStep =
  | { type: "thought"; text: string }
  | { type: "tool"; tool: GeminiConversationTool };

type GeminiPreview = { mimeType: string; data: string };

export type GeminiConversationDetail = {
  cid: string;
  messages: {
    id: string;
    role: "user" | "assistant";
    text: string;
    images?: GeminiPreview[];
    thoughts?: string[];
    tools?: GeminiConversationTool[];
    wakeupTurn?: string;
    steps?: GeminiConversationStep[];
  }[];
  continuation: GeminiContinuation;
  updated: number;
};

export type GeminiBootstrap = {
  snlM0e: string;
  bl: string;
  fsid: string;
  language: string;
  email: string;
  apiKey: string;
  speechKey: string;
  serverToken: string;
  defaultModel: GeminiModel;
  models: GeminiModel[];
  tierCode: number;
  enterpriseTier: number;
};

export type GeminiContinuation = {
  cid: string;
  rid: string;
  rcid: string;
  token: string;
  turns: number;
  modelMode: number;
};

function unescapeJsUnicode(value: string): string {
  return value.replace(/\\u([0-9a-fA-F]{4})/g, (_, hex) => String.fromCharCode(parseInt(hex, 16)));
}

function firstMatch(html: string, ...patterns: RegExp[]): string {
  for (const pattern of patterns) {
    const match = html.match(pattern);
    if (match?.[1]) return unescapeJsUnicode(match[1]);
  }
  return "";
}

export function parseBootstrapHtml(
  html: string,
): Omit<GeminiBootstrap, "defaultModel" | "models" | "tierCode" | "enterpriseTier"> {
  const snlM0e = firstMatch(html, /"SNlM0e":"([^"]+)"/);
  const bl = firstMatch(html, /"cfb2h":"([^"]+)"/);
  const fsid = firstMatch(html, /"FdrFJe":"([^"]+)"/, /"f\.sid":"([^"]+)"/);
  const language = firstMatch(html, /"TuX5cc":"([^"]+)"/) || "en";
  const email = firstMatch(html, /"oPEP7c":"([^"]+)"/);
  const apiKey = firstMatch(html, /"d2zJAe":"([^"]+)"/);
  const speechKey = firstMatch(html, /"VVlN6d":"([^"]+)"/);
  const serverToken = firstMatch(html, /"PI9WOb":"([^"]+)"/);

  if (!snlM0e) {
    throw new Error(
      "Gemini Web session is not signed in (SNlM0e missing). Import fresh Google session cookies.",
    );
  }
  if (!bl || !fsid || !apiKey || !serverToken) {
    throw new Error(
      "Gemini Web page is missing required bootstrap tokens (cfb2h/FdrFJe/d2zJAe/PI9WOb).",
    );
  }
  return { snlM0e, bl, fsid, language, email, apiKey, speechKey, serverToken };
}

function appendVarint(out: number[], value: number | bigint): void {
  let v = typeof value === "bigint" ? value : BigInt(Math.trunc(value));
  if (v < 0n) v = BigInt.asUintN(64, v);
  while (v >= 0x80n) {
    out.push(Number((v & 0x7fn) | 0x80n));
    v >>= 7n;
  }
  out.push(Number(v));
}

function appendTag(out: number[], fieldNumber: number, wireType: number): void {
  appendVarint(out, (fieldNumber << 3) | wireType);
}

export function encodeJSPB(values: unknown[]): Uint8Array {
  const out: number[] = [];
  for (let i = 0; i < values.length; i++) {
    const item = values[i];
    const fieldNumber = i + 1;
    if (item === null || item === undefined) continue;
    if (typeof item === "number") {
      appendTag(out, fieldNumber, 0);
      appendVarint(out, item);
    } else if (typeof item === "bigint") {
      appendTag(out, fieldNumber, 0);
      appendVarint(out, item);
    } else if (typeof item === "string" || item instanceof Uint8Array) {
      const bytes = typeof item === "string" ? new TextEncoder().encode(item) : item;
      appendTag(out, fieldNumber, 2);
      appendVarint(out, bytes.length);
      for (const b of bytes) out.push(b);
    } else if (Array.isArray(item)) {
      if (item.length > 0 && item.every((el) => typeof el === "number")) {
        const packed: number[] = [];
        for (const el of item as number[]) appendVarint(packed, el);
        appendTag(out, fieldNumber, 2);
        appendVarint(out, packed.length);
        for (const b of packed) out.push(b);
      } else {
        const nested = encodeJSPB(item);
        appendTag(out, fieldNumber, 2);
        appendVarint(out, nested.length);
        for (const b of nested) out.push(b);
      }
    } else {
      throw new Error(`encodeJSPB: unsupported value at field ${fieldNumber}`);
    }
  }
  return new Uint8Array(out);
}

export function pbVarintField(fieldNumber: number, value: number | bigint): number[] {
  const out: number[] = [];
  appendTag(out, fieldNumber, 0);
  appendVarint(out, value);
  return out;
}

export function pbBytesField(fieldNumber: number, bytes: Uint8Array | number[]): number[] {
  const out: number[] = [];
  appendTag(out, fieldNumber, 2);
  appendVarint(out, bytes.length);
  for (let i = 0; i < bytes.length; i++) out.push(bytes[i]!);
  return out;
}

export function pbStringField(fieldNumber: number, value: string): number[] {
  return pbBytesField(fieldNumber, new TextEncoder().encode(value));
}

function encodeProcessSessionTurn(params: {
  promptText: string;
  attachments?: GeminiUploadedAttachment[];
  model: Pick<GeminiModel, "hash" | "mode">;
  language: string;
  requestID: string;
  continuation?: GeminiContinuation | null;
}): { setup: Uint8Array; prompt: Uint8Array } {
  const lang = params.language || "en";
  const isNew = !params.continuation?.cid;
  const contBytes = params.continuation?.cid
    ? pbBytesField(72, [
        ...pbStringField(1, params.continuation.cid),
        ...(params.continuation.token ? pbStringField(8, params.continuation.token) : []),
      ])
    : [];
  // Each upload is announced in setup and referenced again in the prompt.
  // Encode it once so both frames carry the same per-image UUID and order.
  const images = (params.attachments ?? []).map(({ blobId, mimeType, name }) => [
    ...pbBytesField(1, [
      ...pbStringField(1, blobId),
      ...pbVarintField(2, 1),
      ...pbStringField(4, mimeType),
      ...pbStringField(5, crypto.randomUUID()),
    ]),
    ...pbStringField(2, name),
  ]);
  const inner1 = [
    ...pbBytesField(1, [
      ...pbBytesField(1, []),
      ...pbVarintField(2, 0),
      ...images.flatMap((image) => pbBytesField(4, image)),
      ...pbVarintField(7, 0),
    ]),
    ...pbBytesField(2, pbStringField(1, lang)),
    ...pbBytesField(7, pbVarintField(1, 1)),
    ...pbVarintField(8, 1),
    ...pbVarintField(11, 1),
    ...pbVarintField(12, 0),
    ...pbVarintField(28, 1),
    ...pbBytesField(42, pbVarintField(1, 2)),
    // Gemini Task (Work) requires fields 50 and 84, independent of model 80.
    ...pbVarintField(50, 40),
    ...pbVarintField(54, 0),
    ...pbStringField(60, params.requestID),
    ...pbVarintField(69, 2),
    ...contBytes,
    ...pbVarintField(80, params.model.mode),
    ...pbVarintField(81, 1),
    ...pbVarintField(84, 1),
    ...pbVarintField(92, 1),
    ...pbVarintField(97, isNew ? 1 : 0),
    ...pbVarintField(99, 1),
  ];
  const header = [
    ...pbVarintField(1, 1),
    ...(params.model.hash ? pbStringField(2, params.model.hash) : []),
    ...pbStringField(3, lang),
    ...pbStringField(4, params.requestID),
    ...pbBytesField(5, [...pbVarintField(1, 1), ...pbVarintField(5, 1)]),
  ];
  const setup = pbBytesField(1, [
    ...pbBytesField(1, header),
    ...pbVarintField(2, 0),
    ...pbBytesField(8, pbBytesField(5, [...pbBytesField(1, inner1), ...pbVarintField(4, 1)])),
  ]);
  const prompt = pbBytesField(2, [
    ...pbVarintField(1, 1),
    ...pbBytesField(9, [
      ...pbStringField(1, params.promptText),
      ...(images.length
        ? pbBytesField(3, images.flatMap((image) => pbBytesField(3, image)))
        : []),
    ]),
  ]);
  return { setup: new Uint8Array(setup), prompt: new Uint8Array(prompt) };
}

export function encodeProcessSessionCancel(): Uint8Array {
  return new Uint8Array(pbBytesField(5, []));
}

export function encodeProcessSessionDisconnect(): Uint8Array {
  return new Uint8Array(pbBytesField(4, pbVarintField(1, 1)));
}

export function parseProtoFields(bytes: Uint8Array): Map<number, (number | Uint8Array)[]> {
  const fields = new Map<number, (number | Uint8Array)[]>();
  let i = 0;
  while (i < bytes.length) {
    let tag = 0;
    let shift = 0;
    while (i < bytes.length) {
      const b = bytes[i++]!;
      tag |= (b & 0x7f) << shift;
      if ((b & 0x80) === 0) break;
      shift += 7;
      if (shift > 35) return fields;
    }
    const fieldNumber = tag >>> 3;
    const wireType = tag & 7;
    if (fieldNumber === 0) break;
    let value: number | Uint8Array;
    if (wireType === 0) {
      let v = 0;
      let s = 0;
      while (i < bytes.length) {
        const b = bytes[i++]!;
        v += (b & 0x7f) * 2 ** s;
        if ((b & 0x80) === 0) break;
        s += 7;
        if (s > 63) return fields;
      }
      value = v;
    } else if (wireType === 2) {
      let len = 0;
      let s = 0;
      while (i < bytes.length) {
        const b = bytes[i++]!;
        len |= (b & 0x7f) << s;
        if ((b & 0x80) === 0) break;
        s += 7;
        if (s > 35) return fields;
      }
      if (len < 0 || i + len > bytes.length) break;
      value = bytes.subarray(i, i + len);
      i += len;
    } else if (wireType === 5) {
      i += 4;
      continue;
    } else if (wireType === 1) {
      i += 8;
      continue;
    } else {
      break;
    }
    const existing = fields.get(fieldNumber);
    if (existing) existing.push(value);
    else fields.set(fieldNumber, [value]);
  }
  return fields;
}

export type ProcessSessionFrame = {
  done: boolean;
  modelHash?: string;
  modelName?: string;
  limitNotice?: string;
  cid?: string;
  rid?: string;
  rcid?: string;
  text?: string;
  thought?: string;
  title?: string;
  token?: string;
  tool?: { id: string; toolName: string; status: "in_progress" | "completed" };
  confirmation?: ProviderConfirmation;
};

type ProtoFields = ReturnType<typeof parseProtoFields>;

function pbFirstBytes(fields: ProtoFields, num: number): Uint8Array | null {
  const v = fields.get(num)?.[0];
  return v instanceof Uint8Array ? v : null;
}

export function pbFirstVarint(fields: ProtoFields, num: number): number | null {
  const v = fields.get(num)?.[0];
  return typeof v === "number" ? v : null;
}

export function pbFirstString(fields: ProtoFields, num: number): string {
  const b = pbFirstBytes(fields, num);
  return b ? new TextDecoder().decode(b) : "";
}

export function nestedMessage(fields: ProtoFields, ...tags: number[]): ProtoFields | undefined {
  for (const tag of tags) {
    const bytes = pbFirstBytes(fields, tag);
    if (!bytes) return;
    fields = parseProtoFields(bytes);
  }
  return fields;
}

export function* repeatedMessages(fields: ProtoFields, tag: number): Iterable<ProtoFields> {
  for (const bytes of fields.get(tag) ?? []) {
    if (bytes instanceof Uint8Array) yield parseProtoFields(bytes);
  }
}

function confirmationButtons(
  card: ProtoFields,
  tag: number,
  kind: ProviderConfirmationOption["kind"],
): ProviderConfirmationOption[] {
  const options: ProviderConfirmationOption[] = [];
  const prefix = kind === "allow_once" ? "allow" : "deny";
  for (const button of repeatedMessages(card, tag)) {
    const label = pbFirstString(button, 1).trim();
    if (!label) continue;
    const reply = nestedMessage(button, 2);
    options.push({
      id: options.length ? `${prefix}_${options.length}` : prefix,
      label,
      replyText: (reply && pbFirstString(reply, 4).trim()) || label,
      kind,
    });
  }
  return options;
}

function extractConfirmationCard(candidate: ProtoFields): ProviderConfirmation | undefined {
  const metadata = nestedMessage(candidate, 13);
  if (!metadata) return;
  for (const entry of repeatedMessages(metadata, 35)) {
    const card = nestedMessage(entry, 154);
    if (!card) continue;
    const title = pbFirstString(card, 3).trim();
    const options = [
      ...confirmationButtons(card, 7, "allow_once"),
      ...confirmationButtons(card, 9, "reject_once"),
    ];
    if (!title || !options.length) continue;
    const parts: string[] = [];
    for (const section of repeatedMessages(card, 12)) {
      const heading = pbFirstString(section, 2).trim();
      const body = pbFirstString(section, 3).trim();
      if (!body) continue;
      parts.push(heading && heading.toLowerCase() !== "details" ? `${heading}:\n${body}` : body);
    }
    const url = nestedMessage(entry, 1);
    const appName = pbFirstString(card, 2).trim() || "Gemini";
    return {
      cardUrl: (url && pbFirstString(url, 1).trim()) || `confirm:${appName}:${title}`,
      appName,
      title,
      details: parts.join("\n\n") || undefined,
      options,
    };
  }
}

export function decodeProcessSessionFrame(b64: string): ProcessSessionFrame | null {
  if (!b64 || b64 === "noop") return null;
  let bin: Uint8Array;
  try {
    bin = new Uint8Array(Buffer.from(b64, "base64"));
  } catch {
    return null;
  }
  const message = nestedMessage(parseProtoFields(bin), 2, 7, 1);
  if (!message) return null;
  const frame: ProcessSessionFrame = { done: pbFirstVarint(message, 1) === 1 };
  const request = nestedMessage(message, 2);
  if (request) {
    const rid = pbFirstString(request, 1);
    if (rid.startsWith("r_")) frame.rid = rid;
  }

  const response = nestedMessage(message, 4, 4);
  if (!response) return frame;
  const hash = pbFirstString(response, 40);
  if (hash) frame.modelHash = hash;
  const name = pbFirstString(response, 43);
  if (name) frame.modelName = name;
  const notice = nestedMessage(response, 53);
  if (notice) {
    frame.limitNotice = [1, 2].map((tag) => {
      const part = nestedMessage(notice, tag);
      return part && pbFirstString(part, 1);
    }).filter(Boolean).join(" ");
  }
  const ids = nestedMessage(response, 2);
  if (ids) {
    const cid = pbFirstString(ids, 1);
    const rid = pbFirstString(ids, 2);
    if (cid) frame.cid = cid;
    if (rid) frame.rid = rid;
  }
  const tool = nestedMessage(response, 7, 2);
  if (tool) {
    const id = pbFirstString(tool, 1);
    const app = nestedMessage(tool, 2);
    const name = (app && pbFirstString(app, 3).trim()) || id;
    if (name) {
      frame.tool = {
        id: id || name,
        toolName: name,
        status: pbFirstVarint(tool, 3) === 4 ? "completed" : "in_progress",
      };
    }
  }
  const candidate = nestedMessage(response, 5);
  if (candidate) {
    const confirmation = extractConfirmationCard(candidate);
    if (confirmation) frame.confirmation = confirmation;
    const rcid = pbFirstString(candidate, 1);
    if (rcid) frame.rcid = rcid;
    const content = nestedMessage(candidate, 2);
    const text = content && pbFirstString(content, 1);
    if (text) frame.text = text;
    const summary = nestedMessage(candidate, 37, 1);
    const thought = summary && pbFirstString(summary, 1);
    if (thought) frame.thought = thought;
  }
  const metadata = nestedMessage(response, 11);
  const title = metadata && pbFirstString(metadata, 1);
  if (title) frame.title = title;
  const token = pbFirstString(response, 26);
  if (token) frame.token = token;
  return frame;
}

export function computeSapisidHash(
  jar: GoogleCookieJar,
  origin: string,
  nowSec = Math.floor(Date.now() / 1000),
): string {
  const stamp = String(nowSec);
  const hash = (name: string) => {
    const val = jar.getValue(name);
    const digest = createHash("sha1").update(`${stamp} ${val} ${origin}`).digest("hex");
    return `${stamp}_${digest}`;
  };
  return `SAPISIDHASH ${hash("SAPISID")} SAPISID1PHASH ${hash("__Secure-1PAPISID")} SAPISID3PHASH ${hash("__Secure-3PAPISID")}`;
}

function channelEscape(value: string): string {
  return encodeURIComponent(value);
}

export function channelZX(): string {
  const limit = 0x7fffffff;
  const r1 = Math.floor(Math.random() * limit);
  const r2 = Math.floor(Math.random() * limit);
  const mixed = Math.abs((r2 ^ (Date.now() | 0)) | 0);
  return r1.toString(36) + mixed.toString(36);
}

function newProtocolID(): string {
  return crypto.randomUUID().toUpperCase();
}

function pageDuration(milliseconds: number): Uint8Array {
  const seconds = Math.trunc(milliseconds / 1000);
  const nanos = Math.trunc((milliseconds - seconds * 1000) * 1e6);
  // Numeric arrays inside JSPB are packed lists, not seconds/nanos messages.
  return encodeJSPB([seconds || null, nanos || null]);
}

function withVariantAndTimezone(header: unknown[], variant = ""): unknown[] {
  const copy = [...header];
  while (copy.length < 27) copy.push(null);
  if (variant) copy[24] = variant;
  copy.push(HOST_TIMEZONE);
  return copy;
}

function valueAt(value: unknown, ...path: number[]): unknown {
  let cur: unknown = value;
  for (const idx of path) {
    if (!Array.isArray(cur) || idx < 0 || idx >= cur.length) return undefined;
    cur = cur[idx];
  }
  return cur;
}

function hasInt(arr: unknown[], target: number): boolean {
  return arr.some((x) => typeof x === "number" && Math.trunc(x) === target);
}

function toBase64(bytes: Uint8Array): string {
  return Buffer.from(bytes).toString("base64");
}

export function isFreeGeminiAccount(
  bootstrap: Pick<GeminiBootstrap, "tierCode" | "enterpriseTier">,
): boolean {
  return bootstrap.tierCode <= 1 && bootstrap.enterpriseTier === 0;
}

function parseAccountTier(payload: unknown[]): { tierCode: number; enterpriseTier: number } {
  const attrs = Array.isArray(payload[16]) ? (payload[16] as unknown[]) : [];
  const caps = Array.isArray(payload[17]) ? (payload[17] as unknown[]) : [];
  let tierCode = 1;
  if (hasInt(attrs, 16) || hasInt(caps, 106)) tierCode = 3;
  else if (hasInt(caps, 198)) tierCode = 6;
  else if (hasInt(attrs, 8) || (hasInt(caps, 19) && !hasInt(caps, 106))) tierCode = 2;
  else if (hasInt(caps, 115)) tierCode = 4;
  let enterpriseTier = 0;
  if (hasInt(attrs, 21)) enterpriseTier = 1;
  else if (hasInt(attrs, 22)) enterpriseTier = 2;
  return { tierCode, enterpriseTier };
}

function normalizeModelLabel(
  shortName: string,
  title: string,
  subtitle: string,
): { displayName: string; description: string } {
  const s = shortName.trim();
  const t = title.trim();
  const sub = subtitle.trim();
  // Gemini Web rows often put the tagline in title ("Everyday help") and the model name in subtitle ("4 Hydrogen")
  if (
    sub &&
    s &&
    sub.toLowerCase().includes(s.toLowerCase()) &&
    t &&
    t.toLowerCase() !== sub.toLowerCase()
  ) {
    return { displayName: sub, description: t };
  }
  if (t && sub && t.toLowerCase() !== sub.toLowerCase()) {
    return { displayName: t, description: sub };
  }
  return { displayName: s || t || sub, description: "" };
}

function parseModelCatalog(payload: unknown[]): {
  defaultModel: GeminiModel;
  models: GeminiModel[];
} {
  const rows = Array.isArray(payload[15]) ? (payload[15] as unknown[]) : [];
  const defaultMode = typeof payload[0] === "number" ? Math.trunc(payload[0]) : 0;
  const models: GeminiModel[] = [];
  for (const rawRow of rows) {
    if (!Array.isArray(rawRow)) continue;
    const hash = typeof rawRow[0] === "string" ? rawRow[0] : "";
    const shortName = typeof rawRow[1] === "string" ? rawRow[1] : "";
    const title =
      (typeof rawRow[11] === "string" && rawRow[11]) ||
      (typeof rawRow[19] === "string" && rawRow[19]) ||
      "";
    const subtitle = typeof rawRow[12] === "string" ? rawRow[12] : "";
    const mode = typeof rawRow[17] === "number" ? Math.trunc(rawRow[17]) : 0;
    if (!hash || !title || !mode) continue;
    const { displayName, description } = normalizeModelLabel(shortName, title, subtitle);
    models.push({
      hash,
      mode,
      displayName,
      description,
      variant: "",
      isDefault: mode === defaultMode,
    });
  }
  if (!models.length) {
    throw new Error("Gemini Web model catalog is empty or unrecognized.");
  }
  if (!models.some((m) => m.isDefault)) models[0]!.isDefault = true;
  const defaultModel = models.find((m) => m.isDefault) ?? models[0]!;
  return { defaultModel, models };
}

function extractBatchRpcPayload(body: string, rpcId: string): unknown[] {
  const cleaned = body.replace(/^\)\]\}'\s*/, "");
  for (const line of cleaned.split("\n")) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("[")) continue;
    try {
      const parsed = JSON.parse(trimmed) as unknown[];
      for (const item of parsed) {
        if (Array.isArray(item) && item[0] === "wrb.fr" && item[1] === rpcId) {
          if (typeof item[2] === "string") {
            return JSON.parse(item[2]) as unknown[];
          }
          if (Array.isArray(item[5]) && typeof item[5][0] === "number") {
            throw new GeminiRpcError(rpcId, item[5][0]);
          }
        }
      }
    } catch (err) {
      if (err instanceof GeminiRpcError) throw err;
      // skip length markers or non-JSON lines
    }
  }
  throw new Error(`Gemini Web batchexecute did not return a ${rpcId} payload.`);
}

export class GeminiWebClient implements Provider {
  private jar: GoogleCookieJar;
  private endpoints: GeminiEndpoints;
  private onSave?: (state: CookieState) => Promise<void>;
  private bootstrap: GeminiBootstrap | null = null;
  private clientID = newProtocolID();
  private reqSeq = 0;
  private reqBase = (() => {
    const now = new Date();
    return now.getHours() * 3600 + now.getMinutes() * 60 + now.getSeconds();
  })();
  private timerOrigin = performance.now();
  private timerLast = 0;
  private rotationBody: string | null = null;
  private rotationTimer: ReturnType<typeof setTimeout> | null = null;
  private rotationActive = false;

  constructor(
    state: CookieState,
    options?: {
      endpoints?: Partial<GeminiEndpoints>;
      onSave?: (state: CookieState) => Promise<void>;
    },
  ) {
    this.jar = new GoogleCookieJar(state);
    const customOrigin =
      options?.endpoints?.geminiOrigin &&
      options.endpoints.geminiOrigin !== DEFAULT_ENDPOINTS.geminiOrigin;
    this.endpoints = {
      ...DEFAULT_ENDPOINTS,
      ...(customOrigin ? { processSessionUrl: "", speechUrl: "" } : {}),
      ...options?.endpoints,
    };
    this.onSave = options?.onSave;
  }

  get info(): {
    connected: boolean;
    email: string;
    model: string;
    models: GeminiModel[];
    defaultModelMode: number;
  } {
    return {
      connected: Boolean(this.bootstrap),
      email: this.bootstrap?.email ?? "",
      model: this.bootstrap?.defaultModel.displayName ?? "",
      models: this.bootstrap?.models ?? [],
      defaultModelMode: this.bootstrap?.defaultModel.mode ?? 0,
    };
  }

  cookieState(): CookieState {
    return this.jar.state();
  }

  private get pathPrefix(): string {
    return this.jar.authUser > 0 ? `/u/${this.jar.authUser}` : "";
  }

  private pageUrl(path: string): string {
    return this.endpoints.geminiOrigin + this.pathPrefix + path;
  }

  private nextReqID(): number {
    return 1 + this.reqBase + this.reqSeq++ * 100000;
  }

  private pageTiming(): unknown[] {
    const perf = Math.floor((performance.now() - this.timerOrigin) * 10) / 10;
    const elapsed = Math.max(0, perf - this.timerLast);
    this.timerLast = perf;
    return [pageDuration(elapsed), pageDuration(Date.now()), HOST_TIMEZONE];
  }

  private async fetchWithCookies(urlStr: string, init: RequestInit = {}): Promise<Response> {
    const url = new URL(urlStr);
    const headers = new Headers(init.headers);
    if (!headers.has("user-agent")) headers.set("user-agent", CHROME_UA);
    if (!headers.has("accept-language")) headers.set("accept-language", "en-US,en;q=0.9");
    const cookieHeader = this.jar.headerFor(url);
    if (cookieHeader) headers.set("cookie", cookieHeader);
    const resp = await fetch(urlStr, { ...init, headers, redirect: "manual" });
    if (this.jar.absorbResponse(url, resp.headers) && this.onSave) {
      await this.onSave(this.jar.state()).catch(() => {});
    }
    return resp;
  }

  private followsRedirect(from: URL, to: URL): boolean {
    const geminiHost = new URL(this.endpoints.geminiOrigin).hostname;
    if (from.hostname === geminiHost && to.hostname === geminiHost) {
      return true;
    }
    if (from.hostname === geminiHost) return to.hostname === "accounts.google.com";
    if (from.hostname === "accounts.google.com") return to.hostname === geminiHost;
    return false;
  }

  private async navigate(target: string): Promise<Response> {
    let current = target;
    for (let hop = 0; hop < 20; hop++) {
      const resp = await this.fetchWithCookies(current, {
        method: "GET",
        headers: {
          accept: "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
          "upgrade-insecure-requests": "1",
          "sec-fetch-dest": "document",
          "sec-fetch-mode": "navigate",
          "sec-fetch-site": "none",
        },
      });
      const loc = resp.headers.get("location");
      if (!loc || resp.status < 300 || resp.status >= 400) return resp;
      const fromUrl = new URL(current);
      const toUrl = new URL(loc, fromUrl);
      if (!this.followsRedirect(fromUrl, toUrl)) return resp;
      current = toUrl.toString();
    }
    throw new Error("Too many redirects while loading Gemini Web.");
  }

  private async batchExecute(
    bootstrap: Pick<GeminiBootstrap, "snlM0e" | "bl" | "fsid">,
    rpcId: string,
    payload: string,
    language = "en",
    allowAuthRefresh = true,
    signal?: AbortSignal,
  ): Promise<unknown[]> {
    const reqId = this.nextReqID();
    const query =
      `rpcids=${rpcId}&source-path=${encodeURIComponent(this.pathPrefix + "/app")}` +
      `&bl=${encodeURIComponent(bootstrap.bl)}&f.sid=${encodeURIComponent(bootstrap.fsid)}` +
      `&hl=${encodeURIComponent(language)}&_reqid=${reqId}&rt=c`;
    const fReq = JSON.stringify([[[rpcId, payload, null, "generic"]]]);
    const form = `f.req=${channelEscape(fReq)}&at=${channelEscape(bootstrap.snlM0e)}&`;
    const genericHeader = JSON.stringify(
      withVariantAndTimezone([
        1,
        null,
        null,
        null,
        null,
        null,
        language,
        null,
        CLIENT_FEATURES,
        null,
        null,
        null,
        null,
        null,
        null,
        null,
        this.clientID,
        [bootstrap.bl],
      ]),
    );
    const resp = await this.fetchWithCookies(
      `${this.pageUrl("/_/BardChatUi/data/batchexecute")}?${query}`,
      {
        signal,
        method: "POST",
        headers: {
          accept: "*/*",
          "content-type": "application/x-www-form-urlencoded;charset=utf-8",
          origin: this.endpoints.geminiOrigin,
          referer: this.endpoints.geminiOrigin + "/",
          "x-same-domain": "1",
          "x-goog-ext-525001261-jspb": genericHeader,
          "x-goog-ext-73010989-jspb": "[]",
        },
        body: form,
      },
    );
    if (!resp.ok) {
      if (
        (resp.status === 401 || resp.status === 403) &&
        allowAuthRefresh &&
        this.bootstrap === bootstrap
      ) {
        return this.retryBatchAfterInit(rpcId, payload, language);
      }
      if (resp.status === 401 || resp.status === 403) {
        this.bootstrap = null;
        throw new GeminiAuthError(
          `Gemini Web RPC ${rpcId} rejected (HTTP ${resp.status}). Re-import Google cookies.`,
        );
      }
      throw new Error(`Gemini Web RPC ${rpcId} failed (HTTP ${resp.status}).`);
    }
    try {
      return extractBatchRpcPayload(await resp.text(), rpcId);
    } catch (err) {
      if (err instanceof GeminiRpcError && err.isAuthError) {
        if (allowAuthRefresh && this.bootstrap === bootstrap) {
          return this.retryBatchAfterInit(rpcId, payload, language);
        }
        this.bootstrap = null;
        throw new GeminiAuthError(
          `Gemini Web session expired (${rpcId} code ${err.code}). Re-import Google cookies.`,
        );
      }
      throw err;
    }
  }

  private async retryBatchAfterInit(
    rpcId: string,
    payload: string,
    language: string,
  ): Promise<unknown[]> {
    this.bootstrap = null;
    try {
      await this.rotateCookies().catch(() => {});
      const refreshed = await this.init();
      return await this.batchExecute(refreshed, rpcId, payload, language, false);
    } catch (err) {
      this.bootstrap = null;
      if (err instanceof GeminiAuthError) throw err;
      throw new GeminiAuthError(err instanceof Error ? err.message : String(err));
    }
  }

  async init(allowRotateRetry = true): Promise<GeminiBootstrap> {
    const resp = await this.navigate(this.pageUrl("/app"));
    if (resp.status >= 300 && resp.status < 400) {
      const loc = resp.headers.get("location") ?? "";
      if (loc.includes("accounts.google.com")) {
        throw new Error(
          "Gemini Web redirected to Google sign-in. Re-import fresh session cookies.",
        );
      }
      if (loc.includes("/sorry")) {
        throw new Error("Google blocked this IP with a /sorry verification challenge.");
      }
      throw new Error(`Unexpected redirect (${resp.status}) while opening Gemini Web.`);
    }
    if (!resp.ok) {
      throw new Error(`Failed to open Gemini Web (HTTP ${resp.status}).`);
    }
    const html = await resp.text();
    let base: ReturnType<typeof parseBootstrapHtml>;
    try {
      base = parseBootstrapHtml(html);
    } catch (err) {
      if (allowRotateRetry && err instanceof Error && err.message.includes("SNlM0e")) {
        await this.rotateCookies().catch(() => null);
        return await this.init(false);
      }
      throw err;
    }

    const catalogPayload = await this.batchExecute(base, "otAQ7b", "[1]", "en");
    const { defaultModel, models } = parseModelCatalog(catalogPayload);
    const { tierCode, enterpriseTier } = parseAccountTier(catalogPayload);

    this.bootstrap = { ...base, defaultModel, models, tierCode, enterpriseTier };
    return this.bootstrap;
  }

  async listMentions(): Promise<GeminiMention[]> {
    const bootstrap = this.bootstrap ?? (await this.init());
    const locale = bootstrap.language || "en-US";
    const fetchTools = async () => {
      return parseMentionableTools(
        await this.batchExecute(bootstrap, "cYRIkd", JSON.stringify([locale]), locale),
      );
    };
    const fetchMcp = async () =>
      parseCustomMcpServers(await this.batchExecute(bootstrap, "SFvMZb", "[]", locale));
    const fetchSkills = async () =>
      parseManagedSkills(await this.batchExecute(bootstrap, "cCSu7", "[]", locale));

    const [toolsRes, mcpRes, skillsRes] = await Promise.allSettled([
      fetchTools(),
      fetchMcp(),
      fetchSkills(),
    ]);
    const rejected = [toolsRes, mcpRes, skillsRes].filter(
      (r): r is PromiseRejectedResult => r.status === "rejected",
    );
    const authFailure = rejected.find(
      (r) =>
        r.reason instanceof GeminiAuthError ||
        (r.reason instanceof GeminiRpcError && r.reason.isAuthError),
    );
    if (authFailure) {
      throw authFailure.reason instanceof GeminiAuthError
        ? authFailure.reason
        : new GeminiAuthError(String(authFailure.reason));
    }
    const combined = [
      ...(toolsRes.status === "fulfilled" ? toolsRes.value : []),
      ...(mcpRes.status === "fulfilled" ? mcpRes.value : []),
      ...(skillsRes.status === "fulfilled" ? skillsRes.value : []),
    ];
    if (combined.length === 0 && rejected.length > 0) {
      const reason =
        rejected[0]!.reason instanceof Error
          ? rejected[0]!.reason.message
          : String(rejected[0]!.reason);
      throw new Error(`Gemini Web mentions failed: ${reason}`);
    }
    const seen = new Set<string>();
    const deduped: GeminiMention[] = [];
    for (const item of combined) {
      const key = `${item.category.toLowerCase()}:${item.name.toLowerCase()}`;
      if (seen.has(key)) continue;
      seen.add(key);
      deduped.push(item);
    }
    return deduped;
  }

  async getUsageLimits(signal?: AbortSignal): Promise<GeminiUsageLimits | null> {
    if (!this.bootstrap) {
      await this.init();
    }
    const variables = {
      includeUsageLimits: true,
      g1Request: {
        entrypoints: [
          "GEMINI_USAGE_SETTINGS_UPGRADE_BANNER",
          "GEMINI_USAGE_SETTINGS_AI_CREDITS_UPSELL_CARD",
          "GEMINI_USAGE_SETTINGS_UPGRADE_AND_CREDITS_BANNER",
        ],
      },
      workspaceRequest: {
        recommendationsForSurfaceRequests: [
          {
            recommendationSurface: {
              rpOnramp: "GEMINI_CHAT_USAGE_LIMITS_UPSELL",
              version: "1",
            },
            maxRecommendationCount: 1,
          },
        ],
      },
    };
    const query = new URLSearchParams({
      query_signature: GRAPHQL_USAGE_LIMITS_SIGNATURE,
      variables: JSON.stringify(variables),
    });
    const url = `${this.pageUrl("/_/BardChatUi/graphql/schemas/GEMINI_WEB_GRAPHQL/executeQuery")}?${query}`;
    const resp = await this.fetchWithCookies(url, {
      method: "GET",
      signal,
      headers: {
        accept: "application/json",
        referer: this.pageUrl("/usage"),
      },
    });
    if (!resp.ok) return null;
    const raw = await resp.json().catch(() => null);
    return parseUsageLimitsPayload(raw);
  }

  async renameConversation(cid: string, title: string): Promise<string> {
    const bootstrap = this.bootstrap ?? (await this.init());
    // UpdateConversation: mask only the title, leaving pin and visibility untouched.
    const payload = await this.batchExecute(
      bootstrap,
      "MUAZcd",
      JSON.stringify([null, [["title"]], [cid, title]]),
      bootstrap.language,
    );
    const updated = payload[1];
    if (!Array.isArray(updated) || updated[0] !== cid || typeof updated[1] !== "string" || !updated[1].trim()) {
      throw new Error("Gemini did not confirm the conversation name.");
    }
    return updated[1];
  }

  async deleteConversation(cid: string): Promise<void> {
    const clean = cid.trim();
    if (!clean) throw new Error("Conversation ID is required.");
    const bootstrap = this.bootstrap ?? (await this.init());
    await this.batchExecute(bootstrap, "GzXR5e", JSON.stringify([clean]), bootstrap.language);
  }

  async listConversations(limit = 100): Promise<GeminiConversationSummary[]> {
    const bootstrap = this.bootstrap ?? (await this.init());
    const cappedLimit = Math.min(Math.max(limit, 1), 100);
    const gqlItems = await this.listConversationsGraphql(cappedLimit).catch(() => null);
    if (gqlItems) return gqlItems;
    const byCid = new Map<string, GeminiConversationSummary>();
    const pageSize = Math.min(cappedLimit, 50);
    const collect = (rows: unknown[]) => {
      for (const row of rows) {
        if (!Array.isArray(row)) continue;
        const cid = typeof row[0] === "string" ? row[0] : "";
        if (!cid || !cid.startsWith("c_")) continue;
        const title = typeof row[1] === "string" && row[1].trim() ? row[1] : "Gemini conversation";
        const tsSec = Array.isArray(row[5]) && typeof row[5][0] === "number" ? row[5][0] : 0;
        const rcid = typeof row[21] === "string" ? row[21] : "";
        const pinned = row[2] === true;
        const running = row[9] === 1;
        const updated = tsSec > 0 ? tsSec * 1000 : Date.now();
        const prev = byCid.get(cid);
        if (!prev || updated > prev.updated) {
          byCid.set(cid, { cid, title, updated, rcid, pinned, running });
        }
      }
    };
    const fetchBucket = async (filterTuple: unknown[]) => {
      let cursor: string | null = null;
      for (let page = 0; page < 5 && byCid.size < cappedLimit; page++) {
        const payload = await this.batchExecute(
          bootstrap,
          "MaZiqc",
          JSON.stringify([pageSize, cursor, filterTuple]),
          bootstrap.language,
        );
        if (Array.isArray(payload[2])) collect(payload[2] as unknown[]);
        if (Array.isArray(payload[0])) collect(payload[0] as unknown[]);
        const nextCursor = typeof payload[1] === "string" && payload[1] ? payload[1] : null;
        if (!nextCursor || nextCursor === cursor) break;
        cursor = nextCursor;
      }
    };
    await fetchBucket([1, null, 1]).catch(() => {});
    await fetchBucket([0, null, 1]);
    return [...byCid.values()]
      .toSorted(
        (a, b) => Number(Boolean(b.pinned)) - Number(Boolean(a.pinned)) || b.updated - a.updated,
      )
      .slice(0, cappedLimit);
  }

  private async listConversationsGraphql(
    limit: number,
  ): Promise<GeminiConversationSummary[] | null> {
    const variables = {
      request: {
        pageSize: limit,
        filter: { includeBot: true, includeRemyGoals: true },
      },
    };
    const query = new URLSearchParams({
      query_signature: GRAPHQL_LIST_CONVERSATIONS_SIGNATURE,
      variables: JSON.stringify(variables),
    });
    const url = `${this.pageUrl("/_/BardChatUi/graphql/schemas/GEMINI_WEB_GRAPHQL/executeQuery")}?${query}`;
    const resp = await this.fetchWithCookies(url, {
      method: "GET",
      headers: {
        accept: "application/json",
        referer: this.pageUrl("/app"),
      },
    });
    if (!resp.ok) return null;
    const raw = await resp.json().catch(() => null);
    const first = Array.isArray(raw) ? raw[0] : raw;
    const rows = (
      first as {
        data?: {
          viewer?: {
            rpcs?: {
              listConversations?: {
                clientConversations?: unknown[];
              };
            };
          };
        };
      } | null
    )?.data?.viewer?.rpcs?.listConversations?.clientConversations;
    if (!Array.isArray(rows)) return null;
    const out: GeminiConversationSummary[] = [];
    const seen = new Set<string>();
    for (const entry of rows) {
      if (!entry || typeof entry !== "object") continue;
      const conv = entry as {
        conversationId?: unknown;
        title?: unknown;
        timestamp?: unknown;
        pinned?: unknown;
        hidden?: unknown;
        conversationState?: unknown;
        unreadMetadata?: { unreadTurnCount?: unknown } | null;
      };
      if (conv.hidden === true) continue;
      const cid = typeof conv.conversationId === "string" ? conv.conversationId : "";
      if (!cid || !cid.startsWith("c_") || seen.has(cid)) continue;
      seen.add(cid);
      const title =
        typeof conv.title === "string" && conv.title.trim()
          ? conv.title.trim()
          : "Gemini conversation";
      const parsedTs = typeof conv.timestamp === "string" ? Date.parse(conv.timestamp) : NaN;
      const updated = Number.isFinite(parsedTs) ? parsedTs : Date.now();
      const state = typeof conv.conversationState === "string" ? conv.conversationState : "";
      const running = state === "CLIENT_CONVERSATION_STATE_RUNNING";
      const alert =
        state === "CLIENT_CONVERSATION_STATE_WAITING_FOR_USER" ||
        state === "CLIENT_CONVERSATION_STATE_FAILED";
      const unreadCount = conv.unreadMetadata?.unreadTurnCount;
      const unread = typeof unreadCount === "number" && unreadCount > 0;
      out.push({
        cid,
        title,
        updated,
        rcid: "",
        pinned: conv.pinned === true,
        running,
        alert,
        unread,
      });
    }
    return out
      .toSorted(
        (a, b) => Number(Boolean(b.pinned)) - Number(Boolean(a.pinned)) || b.updated - a.updated,
      )
      .slice(0, limit);
  }

  private async readMedia(source: string, kind: "image" | "video", signal: AbortSignal): Promise<GeminiPreview | null> {
    let url = new URL(source);
    const video = kind === "video";
    const origin = video ? "https://contribution.usercontent.google.com" : "https://lh3.googleusercontent.com";
    if (url.origin !== origin) return null;
    if (!video) url.pathname += "=s512";
    const slot = String(this.jar.authUser);
    // Private uploads bounce through lh3.google.com for authorization.
    // Check each hop before selecting cookies; never replay a signed URL.
    for (let hop = 0; hop < 4; hop++) {
      if (url.origin !== origin && (video || url.origin !== "https://lh3.google.com")) return null;
      if (url.username || url.password) return null;
      url.searchParams.set("authuser", slot);
      const response = await this.fetchWithCookies(url.href, { signal });
      const location = response.headers.get("location");
      if (response.status >= 300 && response.status < 400 && location) {
        await response.body?.cancel();
        url = new URL(location, url);
        continue;
      }
      const mimeType = response.headers.get("content-type")?.split(";")[0]?.trim().toLowerCase();
      const limit = video ? 20 << 20 : 1 << 20;
      if (!response.ok || !response.body || !mimeType ||
          (video ? mimeType !== "video/mp4" : !/^image\/(png|jpeg|webp|gif|avif)$/.test(mimeType)) ||
          Number(response.headers.get("content-length")) > limit) {
        await response.body?.cancel();
        return null;
      }
      const chunks: Uint8Array[] = [];
      let size = 0;
      for await (const bytes of response.body) {
        size += bytes.length;
        if (size > limit) return null;
        chunks.push(bytes);
      }
      return size ? { mimeType, data: Buffer.concat(chunks).toString("base64") } : null;
    }
    return null;
  }

  // WebChannel sometimes identifies only the app. Read the current
  // turn's tool metadata without downloading previews or earlier pages.
  async getTurnTools(cid: string, rid: string, signal: AbortSignal): Promise<GeminiConversationTool[]> {
    const bootstrap = this.bootstrap;
    if (!bootstrap || !rid) return [];
    const payload = await this.batchExecute(
      bootstrap,
      "hNvQHb",
      JSON.stringify([cid, 1, null, 1, [0], [4], null, 1]),
      bootstrap.language,
      false,
      signal,
    );
    const turn = valueAt(payload, 0, 0);
    if (!Array.isArray(turn) || valueAt(turn, 0, 0) !== cid || valueAt(turn, 0, 1) !== rid) return [];
    return extractTurnSteps(turn, undefined, rid).tools;
  }

  // Resolve the provider's placeholder against this conversation only. Never
  // put signed URLs or video bytes into the transcript or its snapshots.
  async readVideo(cid: string, path: string): Promise<GeminiPreview | null> {
    const id = /^gemini-video\/(\d+)\.mp4$/.exec(path)?.[1];
    if (!id) return null;
    const signal = AbortSignal.timeout(30_000);
    for await (const turns of this.conversationPages(cid, signal)) {
      for (const turn of turns) {
        const candidates = valueAt(turn, 3, 0);
        if (!Array.isArray(candidates)) continue;
        for (const candidate of candidates) {
          // Unlike the surrounding positional arrays, extensions are keyed by field number.
          const extensions = valueAt(candidate, 12, 0);
          if (!extensions || typeof extensions !== "object" || !("60" in extensions)) continue;
          const videos = valueAt(extensions[60], 0);
          if (!Array.isArray(videos)) continue;
          for (const video of videos) {
            const file = valueAt(video, 0, 0);
            const name = valueAt(file, 2);
            const source = valueAt(file, 7, 1);
            if (name === `generated_video_${id}.mp4` &&
                valueAt(file, 11) === "video/mp4" && typeof source === "string") {
              return this.readMedia(source, "video", signal);
            }
          }
        }
      }
    }
    return null;
  }

  private async *conversationPages(cid: string, signal?: AbortSignal) {
    const bootstrap = this.bootstrap ?? (await this.init());
    let cursor: string | null = null;
    for (let page = 0; page < 4; page++) {
      const payload = await this.batchExecute(
        bootstrap,
        "hNvQHb",
        JSON.stringify([cid, 50, cursor, 1, [0], [4], null, 1]),
        bootstrap.language,
        !signal,
        signal,
      );
      const pageTurns = Array.isArray(payload[0]) ? (payload[0] as unknown[]) : [];
      yield pageTurns;
      const nextCursor = typeof payload[1] === "string" && payload[1] ? payload[1] : null;
      if (!nextCursor || nextCursor === cursor) break;
      cursor = nextCursor;
    }
  }

  async getConversation(cid: string): Promise<GeminiConversationDetail> {
    const bootstrap = this.bootstrap ?? (await this.init());
    const rawTurns: unknown[] = [];
    for await (const page of this.conversationPages(cid)) rawTurns.push(...page);
    if (rawTurns.length === 0) {
      throw new ConversationGoneError("Conversation no longer exists.");
    }
    // History is newest first. Restore the last turn's mode only if this
    // account still offers it.
    const savedMode = valueAt(rawTurns, 0, 3, 24);
    const model = bootstrap.models.find((m) => m.mode === savedMode) ?? bootstrap.defaultModel;
    const turns = rawTurns.toReversed();
    const messages: GeminiConversationDetail["messages"] = [];
    const previews: { message: typeof messages[number]; sources: string[] }[] = [];
    let lastRid = "";
    let lastRcid = "";
    let latestUpdated = 0;
    for (const rawTurn of turns) {
      if (!Array.isArray(rawTurn)) continue;
      const ids = Array.isArray(rawTurn[0]) ? rawTurn[0] : [];
      const rid = typeof ids[1] === "string" ? ids[1] : "";
      if (rid) lastRid = rid;
      const tsSec =
        Array.isArray(rawTurn[4]) && typeof rawTurn[4][0] === "number" ? rawTurn[4][0] : 0;
      if (tsSec > 0) latestUpdated = Math.max(latestUpdated, tsSec * 1000);

      const promptParts = valueAt(rawTurn, 2, 0);
      const userText = Array.isArray(promptParts)
        ? promptParts
            .filter((p): p is string => typeof p === "string")
            .join("\n")
            .trim()
        : typeof promptParts === "string"
          ? promptParts.trim()
          : "";
      const syntheticContinue = isSyntheticAutoContinuePrompt(userText);
      const displayUserText = syntheticContinue ? "" : visibleGeminiPrompt(userText);
      const files = valueAt(promptParts, 4, 0, 3);
      const images = Array.isArray(files)
        ? files.filter((file) => typeof file?.[11] === "string" && file[11].startsWith("image/"))
        : [];
      if (displayUserText || images.length) {
        const message = { id: `${rid || crypto.randomUUID()}:u`, role: "user" as const, text: displayUserText };
        messages.push(message);
        if (images.length) {
          previews.push({ message, sources: images.map((file) => file[3]).filter((url) => typeof url === "string") });
        }
      }

      const candidates = valueAt(rawTurn, 3, 0);
      const firstCand = Array.isArray(candidates)
        ? candidates.find((c): c is unknown[] => Array.isArray(c))
        : undefined;
      let chosenRcid = "";
      let replyText = "";
      if (Array.isArray(candidates)) {
        for (const cand of candidates) {
          if (!Array.isArray(cand)) continue;
          const rcid = typeof cand[0] === "string" ? cand[0] : "";
          if (rcid) {
            lastRcid = rcid;
            if (!chosenRcid) chosenRcid = rcid;
          }
          const rawParts = cand[1];
          const rawReplyText = Array.isArray(rawParts)
            ? rawParts
                .filter((p): p is string => typeof p === "string")
                .join("\n")
                .trim()
            : typeof rawParts === "string"
              ? rawParts.trim()
              : "";
          const cleaned = cleanGeminiMarkdown(rawReplyText);
          const stripped = stripAutoContinueMarker(cleaned);
          if (stripped.text || stripped.continued) {
            replyText = stripped.text;
            if (rcid) chosenRcid = rcid;
            break;
          }
        }
      }
      const { steps, thoughts, tools } = extractTurnSteps(rawTurn, firstCand, rid || chosenRcid);
      if (replyText || thoughts.length > 0 || tools.length > 0) {
        messages.push({
          id: chosenRcid || `${rid || crypto.randomUUID()}:a`,
          role: "assistant",
          text: replyText,
          thoughts: thoughts.length > 0 ? thoughts : undefined,
          tools: tools.length > 0 ? tools : undefined,
          wakeupTurn: userText.match(
            /\nFor schedule_wakeup, pass ticket="[a-f0-9]{24}:([a-f0-9]{32})" for this turn only\.\n<\/mekugi-session-context>$/,
          )?.[1],
          steps: steps.length > 0 ? steps : undefined,
        });
      }
    }
    if (previews.length) {
      // Prioritize recent turns. Leave room in the bridge's 16 MiB send
      // queue for the transcript and preserve attachment order within a turn.
      const signal = AbortSignal.timeout(8000);
      let remaining = 8 << 20;
      const jobs = previews.reverse().flatMap(({ message, sources }) =>
        sources.map((source) => ({ message, source })),
      );
      for (let i = 0; i < jobs.length && remaining && !signal.aborted; i += 4) {
        const batch = jobs.slice(i, i + 4);
        const results = await Promise.all(batch.map(({ source }) =>
          this.readMedia(source, "image", signal).catch(() => null),
        ));
        for (const [index, image] of results.entries()) {
          if (!image || image.data.length > remaining) continue;
          remaining -= image.data.length;
          (batch[index]!.message.images ??= []).push(image);
        }
      }
      for (const { message } of previews) {
        if (!message.text && !message.images?.length) message.text = "[Image unavailable]";
      }
    }
    return {
      cid,
      messages,
      continuation: {
        cid,
        rid: lastRid,
        rcid: lastRcid,
        token: "",
        turns: turns.length,
        modelMode: model.mode,
      },
      updated: latestUpdated || Date.now(),
    };
  }

  startRotation(intervalMs = 9 * 60_000): void {
    this.stopRotation();
    this.rotationActive = true;
    const schedule = (delayMs: number) => {
      if (!this.rotationActive) return;
      this.rotationTimer = setTimeout(() => {
        this.rotationTimer = null;
        void this.rotateCookies()
          .then((serverIntervalMs) => {
            const nextMs = serverIntervalMs
              ? Math.max(60_000, Math.min(intervalMs, serverIntervalMs))
              : intervalMs;
            schedule(nextMs);
          })
          .catch((err) => {
            console.error("Gemini cookie rotation failed:", (err as Error).message);
            schedule(intervalMs);
          });
      }, delayMs);
    };
    schedule(0);
  }

  stopRotation(): void {
    this.rotationActive = false;
    if (this.rotationTimer) {
      clearTimeout(this.rotationTimer);
      this.rotationTimer = null;
    }
  }

  async rotateCookies(): Promise<number | null> {
    if (!this.rotationBody) {
      const pageResp = await this.fetchWithCookies(this.endpoints.rotatePageUrl, {
        method: "GET",
        headers: {
          accept: "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
          referer: this.endpoints.geminiOrigin + "/",
          "sec-fetch-dest": "iframe",
          "sec-fetch-mode": "navigate",
          "sec-fetch-site": "same-site",
        },
      });
      if (pageResp.ok) {
        const html = await pageResp.text();
        const match = html.match(
          /init\('(-?\d+)',\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)\s*\)/,
        );
        if (match) {
          const f0 = Number(match[2]);
          const f2 = Number(match[3]);
          const f3 = Number(match[4]);
          const fields: (string | number | null)[] = [f0 || null, match[1]!];
          if (f2 || f3) fields.push(f2 || null);
          if (f3) fields.push(f3);
          this.rotationBody = JSON.stringify(fields);
        }
      }
    }
    const body = this.rotationBody ?? '[000,"-0000000000000000000"]';
    const resp = await this.fetchWithCookies(this.endpoints.rotateCookiesUrl, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        origin: "https://accounts.google.com",
        referer: this.endpoints.rotatePageUrl,
        "sec-fetch-dest": "empty",
        "sec-fetch-mode": "same-origin",
        "sec-fetch-site": "same-origin",
      },
      body,
    });
    if (!resp.ok) {
      this.rotationBody = null;
      throw new Error(`RotateCookies returned HTTP ${resp.status}`);
    }
    const raw = await resp.text();
    const stripped = raw.replace(/^\)\]\}'\s*/, "");
    try {
      const parsed = JSON.parse(stripped) as unknown;
      if (Array.isArray(parsed)) {
        const hfcr = parsed.find(
          (item): item is [string, number] =>
            Array.isArray(item) && item[0] === "identity.hfcr" && typeof item[1] === "number",
        );
        if (hfcr && hfcr[1] > 0) return Math.round(hfcr[1] * 1000);
      }
    } catch {
      // Non-JSON or alternate format; fall back to caller's default interval.
    }
    return null;
  }

  speechChannel() {
    const { speechUrl, geminiOrigin } = this.endpoints;
    const { speechKey, language } = this.bootstrap ?? {};
    if (!speechKey || !speechUrl) throw new Error("Gemini Web speech is unavailable.");
    const headers = {
      origin: geminiOrigin,
      referer: geminiOrigin + "/",
      authorization: computeSapisidHash(this.jar, geminiOrigin),
      "x-goog-authuser": String(this.jar.authUser),
      "x-goog-api-key": speechKey,
      "x-goog-encode-response-if-executable": "base64",
      "x-webchannel-content-type": "application/x-protobuf",
      "content-type": "application/x-www-form-urlencoded",
    };
    return {
      language: language || "en-US",
      request: (query: string, signal: AbortSignal, body?: string) =>
        this.fetchWithCookies(speechUrl + "?" + query, {
          method: body === undefined ? "GET" : "POST", headers, signal, body,
        }),
    };
  }

  private buildChannelHeaders(
    bootstrap: GeminiBootstrap,
    model: GeminiModel,
    requestID: string,
  ): string {
    const { tierCode, enterpriseTier } = bootstrap;
    const useEnterprise = enterpriseTier !== 0 && tierCode !== 3 && tierCode !== 6;
    const modelHeader = encodeJSPB(
      withVariantAndTimezone(
        [
          1,
          null,
          null,
          null,
          model.hash,
          null,
          bootstrap.language,
          0,
          CLIENT_FEATURES,
          null,
          null,
          useEnterprise ? null : tierCode,
          useEnterprise ? enterpriseTier : null,
          null,
          model.mode,
          null,
          this.clientID,
          [bootstrap.bl],
          null,
          this.pageTiming(),
        ],
        model.variant,
      ),
    );
    const lines = [
      `Authorization:${computeSapisidHash(this.jar, this.endpoints.geminiOrigin)}`,
      `X-Goog-AuthUser:${this.jar.authUser}`,
      `X-Goog-Api-Key:${bootstrap.apiKey}`,
      `X-Server-Token:${bootstrap.serverToken}`,
      `x-goog-ext-525001261-bin:${toBase64(modelHeader)}`,
      `x-goog-ext-73010989-bin:${toBase64(encodeJSPB([0]))}`,
      `x-goog-ext-525005358-bin:${toBase64(encodeJSPB([requestID, 1]))}`,
      `x-goog-ext-73010990-bin:${toBase64(encodeJSPB([0, 0, 0]))}`,
      "X-WebChannel-Content-Type:application/x-protobuf",
    ];
    return lines.join("\r\n") + "\r\n";
  }

  private async channelRequest(
    method: "GET" | "POST",
    query: string,
    body?: string,
    beacon = false,
    signal?: AbortSignal,
  ): Promise<Response> {
    const headers: Record<string, string> = {
      accept: "*/*",
      origin: this.endpoints.geminiOrigin,
      referer: this.endpoints.geminiOrigin + "/",
      "sec-fetch-site": "same-site",
      "sec-fetch-dest": "empty",
      "sec-fetch-mode": beacon ? "no-cors" : "cors",
    };
    if (beacon) headers["content-type"] = "text/plain;charset=UTF-8";
    else if (method === "POST") headers["content-type"] = "application/x-www-form-urlencoded";
    return this.fetchWithCookies(`${this.endpoints.processSessionUrl}?${query}`, {
      method,
      headers,
      body: method === "POST" ? (body ?? "") : undefined,
      signal,
    });
  }

  async uploadFile(
    bytes: Uint8Array<ArrayBuffer>,
    mimeType: string,
    filename?: string,
  ): Promise<GeminiUploadedAttachment> {
    const cleanMime = mimeType.trim() || "application/octet-stream";
    const ext = cleanMime.startsWith("image/") ? cleanMime.slice("image/".length).split("+")[0] || "png" : "bin";
    const name = filename?.trim() || `upload.${ext}`;
    const form = new FormData();
    form.append("file", new Blob([bytes], { type: cleanMime }), name);
    const uploadUrl = new URL(this.endpoints.uploadUrl);
    if (this.jar.authUser > 0) {
      uploadUrl.searchParams.set("authuser", String(this.jar.authUser));
    }
    const resp = await this.fetchWithCookies(uploadUrl.toString(), {
      method: "POST",
      headers: {
        "push-id": UPLOAD_PUSH_ID,
        "x-goog-authuser": String(this.jar.authUser),
        origin: this.endpoints.geminiOrigin,
        referer: this.pageUrl("/"),
      },
      body: form,
    });
    if (!resp.ok) {
      throw new Error(`Gemini file upload failed (HTTP ${resp.status}).`);
    }
    const blobId = (await resp.text()).trim();
    if (!blobId) {
      throw new Error("Gemini file upload returned an empty blob ID.");
    }
    return {
      name,
      blobId,
      mimeType: cleanMime,
    };
  }

  async *stream(
    input: string,
    continuation: string | null,
    options?: {
      modelMode?: number;
      onRetry?: (message: string, usage: GeminiUsageLimits | null) => void;
      instructions?: string;
      mentions?: ProviderMention[];
      attachments?: GeminiUploadedAttachment[];
      knownUsage?: GeminiUsageLimits | null;
      signal?: AbortSignal;
    },
  ): AsyncIterable<ProviderEvent> {
    const bootstrap = this.bootstrap ?? (await this.init());
    const selectedModel = options?.modelMode === undefined
      ? bootstrap.defaultModel
      : bootstrap.models.find((m) => m.mode === options.modelMode);
    if (!selectedModel) throw new Error(`Gemini mode ${options?.modelMode} is unavailable.`);
    let prev: GeminiContinuation | null = null;
    if (continuation) {
      try {
        const parsed = JSON.parse(continuation) as Partial<GeminiContinuation>;
        if (!parsed.cid || !parsed.rid) throw new StaleContinuation("Invalid continuation");
        prev = {
          cid: parsed.cid,
          rid: parsed.rid,
          rcid: parsed.rcid ?? "",
          token: parsed.token ?? "",
          turns: parsed.turns ?? 1,
          modelMode: parsed.modelMode ?? selectedModel.mode,
        };
      } catch {
        throw new StaleContinuation("Invalid saved Gemini Web continuation.");
      }
    }

    const prompt = buildGeminiPrompt(input, options?.mentions);
    const promptText = options?.instructions
      ? `${prompt}${SESSION_CONTEXT_START}${options.instructions}${SESSION_CONTEXT_END}`
      : prompt;
    const signal = options?.signal;
    const isLimitedModel =
      selectedModel.mode !== bootstrap.defaultModel.mode &&
      selectedModel.displayName.toLowerCase() !== "auto";
    let knownUsage = options?.knownUsage ?? null;
    let unconfirmedRetries = 0;
    for (;;) {
      signal?.throwIfAborted();
      if (isLimitedModel && knownUsage && !knownUsage.useOverageAiCredits) {
        const knownReset = exhaustedUntil(knownUsage);
        if (knownReset > Date.now()) {
          const timeout = AbortSignal.timeout(10_000);
          const fresh = await this.getUsageLimits(
            signal ? AbortSignal.any([signal, timeout]) : timeout,
          ).catch(() => knownUsage);
          signal?.throwIfAborted();
          knownUsage = fresh;
          const now = Date.now();
          const reset = !fresh?.useOverageAiCredits ? exhaustedUntil(fresh) : 0;
          if (reset > now && reset - now <= 2_147_483_647) {
            const when = new Date(reset).toISOString();
            options?.onRetry?.(
              `Gemini usage limit reached for ${selectedModel.displayName}. Retrying ${selectedModel.displayName} at ${when}.`,
              fresh,
            );
            await sleep(reset - now, undefined, { signal });
            knownUsage = null;
            continue;
          }
        }
      }
      // ACP cannot retract text, permissions, tools or draft mappings. Hold
      // every event until the first model metadata identifies this attempt.
      const pending: ProviderEvent[] = [];
      let verified = false;
      let published = false;
      let toolStarted = false;
      try {
        const stream = this.streamProcessSession(
          promptText, prev, this.bootstrap ?? bootstrap, selectedModel, options?.attachments, signal,
        );
        for await (const event of stream) {
          if (event.type === "model") {
            toolStarted ||= event.hasTool;
            const media = /^(Nano Banana|Lyria)/.test(event.name);
            const hashMismatch = Boolean(event.hash && event.hash !== selectedModel.hash);
            const nameMismatch = Boolean(
              event.name &&
              selectedModel.displayName &&
              selectedModel.displayName.toLowerCase() !== "auto" &&
              event.name.toLowerCase() !== selectedModel.displayName.toLowerCase(),
            );
            if (!media && (hashMismatch || nameMismatch)) {
              throw new GeminiRetry(
                `Gemini substituted ${event.name || "another model"} for ${selectedModel.displayName}.` +
                (event.notice ? " " + event.notice : ""),
                noticeReset(event.notice),
              );
            }
            const identityConfirmed =
              Boolean(event.hash && event.hash === selectedModel.hash) ||
              Boolean(!event.hash && event.name && !nameMismatch);
            if (!identityConfirmed || verified) continue;
            verified = true;
            if (pending.length) {
              published = true;
              yield* pending;
              pending.length = 0;
            }
          } else if (verified) {
            published = true;
            yield event;
          } else {
            toolStarted ||= event.type === "tool";
            pending.push(event);
          }
        }
        if (!verified) throw new Error("Gemini did not identify the responding model.");
        return;
      } catch (err) {
        if (!(err instanceof GeminiRetry)) throw err;
        if (toolStarted) {
          throw new Error(`${err.message} Not retrying because a tool may have run.`);
        }
        if (published) throw err;
        signal?.throwIfAborted();
        const timeout = AbortSignal.timeout(10_000);
        const usage = await this.getUsageLimits(
          signal ? AbortSignal.any([signal, timeout]) : timeout,
        ).catch(() => null);
        signal?.throwIfAborted();
        const now = Date.now();
        const advised = err.retryAt && err.retryAt > now ? err.retryAt : 0;
        const reset = Math.max(exhaustedUntil(usage), advised);
        // A model mismatch without a quota signal can also mean a catalog
        // change. Do not create an endless series of rejected conversations.
        if (reset > now) unconfirmedRetries = 0;
        else if (++unconfirmedRetries > 2) throw err;
        const retryAt = reset > now ? reset : now + 1000 * 2 ** (unconfirmedRetries - 1);
        if (retryAt - now > 2_147_483_647) throw err;
        const when = new Date(retryAt).toISOString();
        options?.onRetry?.(`${err.message} Retrying ${selectedModel.displayName} at ${when}.`, usage);
        await sleep(retryAt - now, undefined, { signal });
      }
    }
  }

  private async *streamProcessSession(
    promptText: string,
    prev: GeminiContinuation | null,
    bootstrap: GeminiBootstrap,
    selectedModel: GeminiModel,
    attachments?: GeminiUploadedAttachment[],
    signal?: AbortSignal,
  ): AsyncIterable<ProviderEvent | { type: "model"; hash: string; name: string; notice?: string; hasTool: boolean }> {
    if (!this.endpoints.processSessionUrl) {
      throw new Error("Gemini Web processSession endpoint is not configured.");
    }
    const checkLimit = (response: Response) => {
      if (response.status === 429) {
        void response.body?.cancel().catch(() => {});
        throw new GeminiRetry("Gemini usage limit reached.", retryAfter(response));
      }
    };
    const requestID = newProtocolID();
    let rid = Math.floor(Math.random() * 90000) + 10000;
    const open = () => {
      const headers = this.buildChannelHeaders(bootstrap, selectedModel, requestID);
      const query = `VER=8&RID=${rid}&CVER=22&X-HTTP-Session-Id=gsessionid&%24httpHeaders=${channelEscape(headers)}&zx=${channelZX()}&t=1`;
      return this.channelRequest("POST", query, "count=0", false, signal);
    };

    let openResp = await open();
    // Refresh only the empty handshake. A poll can fail after Google has
    // accepted the prompt, even if no events reached the client yet.
    if ((openResp.status === 401 || openResp.status === 403) && !signal?.aborted) {
      await openResp.body?.cancel();
      this.bootstrap = null;
      bootstrap = await this.init();
      const refreshed = bootstrap.models.find((m) => m.mode === selectedModel.mode);
      if (!refreshed) {
        throw new Error(`Gemini Web model ${selectedModel.displayName} is no longer available.`);
      }
      selectedModel = refreshed;
      openResp = await open();
    }
    if (!openResp.ok) {
      checkLimit(openResp);
      if (openResp.status === 401 || openResp.status === 403) {
        this.bootstrap = null;
        throw new GeminiAuthError(
          `Gemini Web processSession rejected (HTTP ${openResp.status}). Re-import Google cookies.`,
        );
      }
      throw new Error(`Failed to open Gemini Web processSession stream (HTTP ${openResp.status}).`);
    }
    const gsessionid = openResp.headers.get("x-http-session-id") ?? "";
    const openBody = await openResp.text();
    const sidMatch = openBody.match(/\["c","([^"]+)"/);
    if (!gsessionid || !sidMatch?.[1]) {
      throw new Error("Gemini Web did not return a valid processSession stream session ID.");
    }
    const sid = sidMatch[1];
    rid++;

    let aid = 0;
    let ofs = 0;
    let disconnected = false;

    const sendProto = async (payload: Uint8Array) => {
      const q = `VER=8&gsessionid=${channelEscape(gsessionid)}&SID=${channelEscape(sid)}&RID=${rid}&AID=${aid}&zx=${channelZX()}&t=1`;
      const body = `count=1&ofs=${ofs}&req0___data__=${encodeURIComponent(toBase64(payload))}`;
      rid++;
      ofs++;
      const resp = await this.channelRequest("POST", q, body, false, pollAbort.signal);
      if (!resp.ok) {
        checkLimit(resp);
        if (resp.status === 401 || resp.status === 403) {
          this.bootstrap = null;
          throw new GeminiAuthError(
            `Gemini Web processSession rejected (HTTP ${resp.status}). Re-import Google cookies.`,
          );
        }
        throw new Error(`Failed to send Gemini Web processSession frame (HTTP ${resp.status}).`);
      }
      await resp.text();
    };

    const disconnect = async (cancel = false) => {
      if (disconnected) return;
      disconnected = true;
      const timeout = AbortSignal.timeout(3000);
      if (cancel) {
        const cq = `VER=8&gsessionid=${channelEscape(gsessionid)}&SID=${channelEscape(sid)}&RID=${rid}&AID=${aid}&zx=${channelZX()}&t=1`;
        const cbody = `count=1&ofs=${ofs}&req0___data__=${encodeURIComponent(toBase64(encodeProcessSessionCancel()))}`;
        rid++;
        ofs++;
        await this.channelRequest("POST", cq, cbody, false, timeout).catch(() => {});
      }
      const q = `VER=8&gsessionid=${channelEscape(gsessionid)}&SID=${channelEscape(sid)}&RID=${rid}&AID=${aid}&zx=${channelZX()}&t=1`;
      const body = `count=1&ofs=${ofs}&req0___data__=${encodeURIComponent(toBase64(encodeProcessSessionDisconnect()))}`;
      rid++;
      ofs++;
      await this.channelRequest("POST", q, body, false, timeout).catch(() => {});
      const tq = `VER=8&gsessionid=${channelEscape(gsessionid)}&SID=${channelEscape(sid)}&RID=${rid}&TYPE=terminate&zx=${channelZX()}`;
      rid++;
      await this.channelRequest("POST", tq, "", true, timeout).catch(() => {});
    };

    const { setup, prompt } = encodeProcessSessionTurn({
      promptText,
      attachments,
      model: selectedModel,
      language: bootstrap.language,
      requestID,
      continuation: prev,
    });

    const pollAbort = new AbortController();
    const onParentAbort = () => pollAbort.abort();
    if (signal) {
      if (signal.aborted) pollAbort.abort();
      else signal.addEventListener("abort", onParentAbort, { once: true });
    }

    let sendError: unknown = null;
    const sendPromise = (async () => {
      await sendProto(setup);
      await sendProto(prompt);
    })().catch((err) => {
      sendError = err;
      pollAbort.abort();
    });

    const nextState: GeminiContinuation = {
      cid: prev?.cid ?? "",
      rid: prev?.rid ?? "",
      rcid: prev?.rcid ?? "",
      token: prev?.token ?? "",
      turns: (prev?.turns ?? 0) + 1,
      modelMode: selectedModel.mode,
    };

    const tools = new Map<string, { callId: string; status: "in_progress" | "completed" }>();
    const seenCards = new Set<string>();
    let lastText = "";
    let lastThought = "";
    let lastContinuationKey = "";
    let receivedRid = false;
    let pendingRejectionText = "";
    let sawDone = false;
    let sawTokenAfterDone = false;
    let finished = false;
    let timedOut = false;
    let doneAt = 0;
    const STREAM_READ_IDLE_MS = 45_000;
    // Neon can take over 90s to return a candidate while heartbeats continue.
    const STREAM_NO_PROGRESS_MS = 240_000;
    const POST_DONE_TOKEN_WAIT_MS = 2_500;
    let lastProgressAt = Date.now();

    const readChunkWithTimeout = async (
      reader: ReadableStreamDefaultReader<string>,
      timeoutMs: number,
    ) => {
      let timer: ReturnType<typeof setTimeout> | null = null;
      try {
        return await Promise.race([
          reader.read(),
          new Promise<"timeout">((resolve) => {
            timer = setTimeout(() => resolve("timeout"), timeoutMs);
          }),
        ]);
      } finally {
        if (timer) clearTimeout(timer);
      }
    };

    try {
      while (!finished && !signal?.aborted) {
        if (sendError) throw sendError;
        if (Date.now() - lastProgressAt >= STREAM_NO_PROGRESS_MS) {
          timedOut = true;
          break;
        }
        const pollQuery = `gsessionid=${channelEscape(gsessionid)}&VER=8&RID=rpc&SID=${channelEscape(sid)}&AID=${aid}&CI=0&TYPE=xmlhttp&zx=${channelZX()}&t=1`;
        let pollResp: Response;
        try {
          pollResp = await this.channelRequest("GET", pollQuery, undefined, false, pollAbort.signal);
        } catch (err) {
          if (sendError) throw sendError;
          if (sawDone && pollAbort.signal.aborted) break;
          throw err;
        }
        if (!pollResp.ok) {
          // A rejected poll does not mean the prompt POST was rejected.
          if (pollResp.status === 401 || pollResp.status === 403) {
            this.bootstrap = null;
            throw new GeminiAuthError(
              `Gemini Web processSession rejected (HTTP ${pollResp.status}). Re-import Google cookies.`,
            );
          }
          throw new Error(`Gemini Web processSession stream failed (HTTP ${pollResp.status}).`);
        }
        if (!pollResp.body) break;
        const reader = pollResp.body.pipeThrough(new TextDecoderStream()).getReader();
        let buf = "";

        try {
          while (!finished) {
            const timeoutMs = sawDone
              ? Math.max(100, POST_DONE_TOKEN_WAIT_MS - (Date.now() - doneAt))
              : Math.min(STREAM_READ_IDLE_MS, Math.max(1000, STREAM_NO_PROGRESS_MS - (Date.now() - lastProgressAt)));
            const readResult = await readChunkWithTimeout(reader, timeoutMs);
            if (readResult === "timeout") {
              if (sawDone) {
                finished = true;
              } else {
                timedOut = true;
                finished = true;
              }
              break;
            }
            const { done, value } = readResult;
            if (done) break;
            buf += value;

            while (!finished && buf.length > 0) {
              const trimmedStart = buf.replace(/^\s+/, "");
              if (trimmedStart !== buf) buf = trimmedStart;
              if (!buf) break;
              const lenMatch = /^(\d+)\r?\n/.exec(buf);
              if (lenMatch) {
                buf = buf.slice(lenMatch[0].length);
                continue;
              }
              const parsed = tryParseLeadingJsonArray(buf);
              if (!parsed) break;
              buf = buf.slice(parsed.consumed);
              for (const entry of parsed.value) {
                if (!Array.isArray(entry) || entry.length < 2) continue;
                const seq = entry[0];
                if (typeof seq === "number" && seq > aid) aid = seq;
                const payloadArr = entry[1];
                const status = payloadArr?.__sm__?.status?.[0]?.[0];
                if (status?.[2]?.[0]?.[1]?.[0] === 1037 || status?.[0] === 8) {
                  throw new GeminiRetry("Gemini usage limit reached.");
                }
                if (!Array.isArray(payloadArr) || typeof payloadArr[0] !== "string") continue;
                if (payloadArr[0] === "noop") continue;
                const frame = decodeProcessSessionFrame(payloadArr[0]);
                if (!frame) continue;

                lastProgressAt = Date.now();
                if (frame.modelHash || frame.modelName || frame.limitNotice) {
                  yield {
                    type: "model", hash: frame.modelHash ?? "", name: frame.modelName ?? "",
                    notice: frame.limitNotice, hasTool: !!frame.tool,
                  };
                }
                if (frame.cid) nextState.cid = frame.cid;
                if (frame.rid) {
                  nextState.rid = frame.rid;
                  receivedRid = true;
                }
                if (frame.rcid) nextState.rcid = frame.rcid;
                if (frame.token) nextState.token = frame.token;

                const contKey = `${nextState.cid}|${nextState.rid}|${nextState.rcid}|${nextState.token}`;
                // A tool-only frame may still carry the preceding turn's
                // saved continuation. Never use that RID for live hydration.
                if (nextState.cid && (receivedRid || !prev) && contKey !== lastContinuationKey) {
                  lastContinuationKey = contKey;
                  yield { type: "continuation", continuation: JSON.stringify(nextState) };
                }

                if (frame.tool) {
                  const { id, toolName, status } = frame.tool;
                  const previous = tools.get(id);
                  if (previous?.status !== status) {
                    const callId = previous?.status === "in_progress"
                      ? previous.callId
                      : crypto.randomUUID();
                    tools.set(id, { callId, status });
                    yield { type: "tool", tool: { callId, toolName, status } };
                  }
                }

                if (frame.confirmation && !seenCards.has(frame.confirmation.cardUrl)) {
                  seenCards.add(frame.confirmation.cardUrl);
                  yield { type: "confirmation", confirmation: frame.confirmation };
                }

                if (frame.thought && frame.thought !== lastThought) {
                  const delta = frame.thought.startsWith(lastThought)
                    ? frame.thought.slice(lastThought.length)
                    : frame.thought;
                  lastThought = frame.thought;
                  if (delta) yield { type: "thought", text: delta };
                }

                if (frame.text) {
                  const cleaned = cleanGeminiMarkdown(frame.text);
                  // Gemini can send an error as a candidate, then repeat or revise
                  // it in the final frame. Don't publish it as an answer.
                  if (
                    !lastText && !lastThought && !tools.size &&
                    GENERIC_BACKEND_REJECTION_RE.test(cleaned.trim())
                  ) {
                    pendingRejectionText = cleaned.trim();
                  } else if (cleaned && cleaned !== lastText) {
                    pendingRejectionText = "";
                    // Preserve whitespace-only increments. A shorter snapshot
                    // cannot retract text already sent through append-only ACP.
                    let delta = "";
                    if (cleaned.startsWith(lastText)) {
                      delta = cleaned.slice(lastText.length);
                    } else if (!lastText.startsWith(cleaned) && lastText.trimEnd() !== cleaned.trimEnd()) {
                      let prefixLen = 0;
                      const maxPrefix = Math.min(lastText.length, cleaned.length);
                      while (prefixLen < maxPrefix && lastText.charCodeAt(prefixLen) === cleaned.charCodeAt(prefixLen)) {
                        prefixLen++;
                      }
                      delta = prefixLen > 0 && lastText.slice(prefixLen).trim() === ""
                        ? cleaned.slice(prefixLen)
                        : cleaned;
                    }
                    if (delta) {
                      lastText = cleaned;
                      yield { type: "append", text: delta };
                    }
                  }
                }

                if (frame.done && !sawDone) {
                  sawDone = true;
                  doneAt = Date.now();
                }
                if (sawDone && frame.token) {
                  sawTokenAfterDone = true;
                  finished = true;
                  break;
                }
              }
            }
          }
        } finally {
          await reader.cancel().catch(() => {});
        }
        if (sawDone && !sawTokenAfterDone) {
          finished = true;
        }
      }
      await sendPromise;
      if (sendError) throw sendError;
    } catch (error) {
      // A rejected setup/prompt POST also aborts an in-progress poll read.
      throw sendError ?? error;
    } finally {
      pollAbort.abort();
      if (signal) signal.removeEventListener("abort", onParentAbort);
      await disconnect(!finished && !sawDone);
    }

    if (pendingRejectionText && !lastText) {
      const modelLabel = selectedModel.displayName || `mode ${selectedModel.mode}`;
      throw new Error(`Gemini Web rejected ${modelLabel} (${pendingRejectionText}).`);
    }
    if (timedOut && !lastText && !lastThought) {
      const modelLabel = selectedModel.displayName || `mode ${selectedModel.mode}`;
      throw new Error(
        `Gemini Web processSession stalled for ${modelLabel} (no response after ${Math.round(STREAM_NO_PROGRESS_MS / 1000)}s).`,
      );
    }
    if (!nextState.cid) {
      throw new Error("Gemini Web processSession ended without a conversation ID.");
    }
    yield { type: "done", continuation: JSON.stringify(nextState) };
  }
}

function usagePercent(value: unknown): number | null {
  const n = typeof value === "number" ? value : typeof value === "string" ? Number(value) : NaN;
  // GraphQL percentageUsed is a fraction. Only a full pool is exhausted.
  if (!Number.isFinite(n) || n < 0 || n > 1) return null;
  return n === 1 ? 100 : Math.min(99, Math.round(n * 100));
}

function findUsageInfoNode(node: unknown, depth = 0): Record<string, unknown> | null {
  if (!node || typeof node !== "object" || depth > 12) return null;
  if (Array.isArray(node)) {
    for (const item of node) {
      const hit = findUsageInfoNode(item, depth + 1);
      if (hit) return hit;
    }
    return null;
  }
  const rec = node as Record<string, unknown>;
  if (Array.isArray(rec.pools)) {
    return rec;
  }
  if (rec.getUsageInfo && typeof rec.getUsageInfo === "object") {
    const hit = findUsageInfoNode(rec.getUsageInfo, depth + 1);
    if (hit) return hit;
  }
  for (const val of Object.values(rec)) {
    if (val && typeof val === "object") {
      const hit = findUsageInfoNode(val, depth + 1);
      if (hit) return hit;
    }
  }
  return null;
}

export function parseUsageLimitsPayload(
  raw: unknown,
  fetchedAt = Date.now(),
): GeminiUsageLimits | null {
  const info = findUsageInfoNode(raw);
  if (!info || !Array.isArray(info.pools)) return null;
  let fiveHour: GeminiUsageWindow | undefined;
  let weekly: GeminiUsageWindow | undefined;
  for (const entry of info.pools) {
    if (!entry || typeof entry !== "object") continue;
    const pool = entry as {
      poolType?: unknown;
      percentageUsed?: unknown;
      gxu?: { windowRefreshesAt?: unknown } | null;
    };
    const used = usagePercent(pool.percentageUsed);
    if (used === null) continue;
    const resetsAt =
      typeof pool.gxu?.windowRefreshesAt === "string" && pool.gxu.windowRefreshesAt.trim()
        ? pool.gxu.windowRefreshesAt.trim()
        : undefined;
    const win: GeminiUsageWindow = {
      usedPercent: used,
      remainingPercent: Math.max(0, 100 - used),
      ...(resetsAt ? { resetsAt } : {}),
    };
    if (pool.poolType === "GXU_FIVE_HOURLY") fiveHour = win;
    else if (pool.poolType === "GXU_WEEKLY") weekly = win;
  }
  if (!fiveHour && !weekly) return null;
  return {
    ...(fiveHour ? { fiveHour } : {}),
    ...(weekly ? { weekly } : {}),
    ...(typeof info.useOverageAiCredits === "boolean"
      ? { useOverageAiCredits: info.useOverageAiCredits }
      : {}),
    fetchedAt,
  };
}

export function cleanGeminiMarkdown(text: string): string {
  if (!text) return "";
  if (!text.includes("googleusercontent.com/")) return text;
  return text
    .replace(/https?:\/\/googleusercontent\.com\/generated_video_content\/(\d+)/g,
      "![Generated video](gemini-video/$1.mp4)")
    .replace(/^[ \t]*https?:\/\/googleusercontent\.com\/[a-z0-9_]+_content\/[A-Za-z0-9_-]+[ \t]*$/gm, "")
    .replace(/https?:\/\/googleusercontent\.com\/[a-z0-9_]+_content\/[A-Za-z0-9_-]+?\d+(?=[A-Z][a-z])/g, "")
    .replace(/https?:\/\/googleusercontent\.com\/[a-z0-9_]+_content\/[^\s)\]]+/g, "")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

function extractTurnSteps(
  rawTurn: unknown[],
  cand: unknown[] | undefined,
  turnScope: string,
): {
  steps: GeminiConversationStep[];
  thoughts: string[];
  tools: GeminiConversationTool[];
} {
  const steps: GeminiConversationStep[] = [];
  const thoughts: string[] = [];
  const tools: GeminiConversationTool[] = [];
  const seenCallIds = new Set<string>();
  const rawSteps = valueAt(rawTurn, 3, 4);
  if (Array.isArray(rawSteps)) {
    let toolIndex = 0;
    for (const rawStep of rawSteps) {
      if (!Array.isArray(rawStep)) continue;
      const payload = rawStep[12];
      if (!Array.isArray(payload)) continue;
      const thoughtText = typeof payload[3] === "string" ? payload[3].trim() : "";
      if (thoughtText) {
        thoughts.push(thoughtText);
        steps.push({ type: "thought", text: thoughtText });
      }
      const toolEntries = payload[0];
      if (Array.isArray(toolEntries)) {
        for (const entry of toolEntries) {
          if (!Array.isArray(entry)) continue;
          const serverName = typeof entry[4] === "string" && entry[4].trim() ? entry[4].trim() : undefined;
          const pair = Array.isArray(entry[7]) && Array.isArray(entry[7][0]) ? entry[7][0] : [];
          const serverId = typeof pair[0] === "string" ? pair[0].trim() : "";
          const rawToolName = typeof pair[1] === "string" && pair[1].trim() ? pair[1].trim() : "";
          const toolName = rawToolName || serverName || serverId || "tool";
          const rawCallId = typeof entry[9] === "string" && entry[9].trim() ? entry[9].trim() : "";
          const callId = rawCallId || `${turnScope || "turn"}_tool_${toolIndex++}`;
          if (seenCallIds.has(callId)) continue;
          seenCallIds.add(callId);
          const rawTs = rawStep[17];
          let timestampMs: number | undefined;
          if (typeof rawTs === "number" && Number.isFinite(rawTs) && rawTs > 0) {
            timestampMs = rawTs > 1e14 ? Math.round(rawTs / 1000) : rawTs > 1e11 ? rawTs : rawTs * 1000;
          } else if (Array.isArray(rawTs) && typeof rawTs[0] === "number" && rawTs[0] > 0) {
            const nanos = typeof rawTs[1] === "number" ? rawTs[1] : 0;
            timestampMs = rawTs[0] * 1000 + Math.round(nanos / 1e6);
          }
          const tool: GeminiConversationTool = {
            callId,
            toolName,
            serverName,
            args: {},
            timestampMs,
            status: "completed",
          };
          tools.push(tool);
          steps.push({ type: "tool", tool });
        }
      }
    }
  }
  if (thoughts.length === 0 && Array.isArray(cand)) {
    const fallbackThoughts = valueAt(cand, 37, 0);
    if (Array.isArray(fallbackThoughts)) {
      for (const entry of fallbackThoughts) {
        if (typeof entry === "string" && entry.trim()) {
          const text = entry.trim();
          thoughts.push(text);
          steps.push({ type: "thought", text });
        }
      }
    }
  }
  return { steps, thoughts, tools };
}

function tryParseLeadingJsonArray(text: string): { value: unknown[]; consumed: number } | null {
  let i = 0;
  while (i < text.length && /\s/.test(text[i]!)) i++;
  if (i >= text.length || text[i] !== "[") return null;
  let depth = 0;
  let inString = false;
  let escape = false;
  for (let j = i; j < text.length; j++) {
    const ch = text[j]!;
    if (inString) {
      if (escape) escape = false;
      else if (ch === "\\") escape = true;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') inString = true;
    else if (ch === "[") depth++;
    else if (ch === "]") {
      depth--;
      if (depth === 0) {
        const slice = text.slice(i, j + 1);
        return { value: JSON.parse(slice) as unknown[], consumed: j + 1 };
      }
    }
  }
  return null;
}

const TOOL_HINT_RE = /^\[Use [^\]]+ for shell, files, and figures\]\s*/i;
const WORKSPACE_HINT_RE = /^\[Workspace: [^\]]+\]\s*/i;

export function prependWorkspaceContext(input: string, cwd?: string): string {
  const trimmedCwd = (cwd ?? "").trim();
  if (!trimmedCwd || input.includes(trimmedCwd)) return input;
  return `[Workspace: ${trimmedCwd}]\n\n${input}`;
}

function buildGeminiPrompt(input: string, mentions?: ProviderMention[]): string {
  if (!mentions?.length) return input;
  const connectorNames: string[] = [];
  const seen = new Set<string>();
  for (const m of mentions) {
    const id = (m.id ?? "").trim();
    const name = (m.name ?? "").trim();
    if (!name || id.startsWith("skill:")) continue;
    const key = name.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    connectorNames.push(name);
  }
  if (!connectorNames.length) return input;

  // A typed @Connector in plain text is not a Gemini mention chip.
  let normalized = input;
  for (const name of connectorNames) {
    const escaped = name.replace(/[.*+?^$()|[\]\\]/g, "\\$&");
    normalized = normalized.replace(new RegExp(`@${escaped}`, "gi"), name);
  }

  const lower = normalized.toLowerCase();
  const missing = connectorNames.filter((name) => !lower.includes(name.toLowerCase()));
  if (!missing.length) return normalized;
  return `[Use ${missing.join(", ")} for shell, files, and figures]\n\n${normalized}`;
}

export function stripAutoContinueMarker(text: string): { text: string; continued: boolean } {
  const trimmedEnd = text.trimEnd();
  if (!trimmedEnd.endsWith(AUTO_CONTINUE_MARKER)) {
    return { text, continued: false };
  }
  const idx = trimmedEnd.length - AUTO_CONTINUE_MARKER.length;
  const lineStart = idx > 0 ? trimmedEnd.lastIndexOf("\n", idx - 1) + 1 : 0;
  if (trimmedEnd.slice(lineStart, idx).trim() !== "") {
    return { text, continued: false };
  }
  return { text: trimmedEnd.slice(0, lineStart).trimEnd(), continued: true };
}

export function isAutoContinueTailPrefix(text: string): boolean {
  let i = 0;
  while (i < text.length && text[i] === "\n") i++;
  while (i < text.length && (text[i] === " " || text[i] === "\t")) i++;
  if (i === text.length) return true;
  const rest = text.slice(i);
  if (AUTO_CONTINUE_MARKER.startsWith(rest)) return true;
  if (!rest.startsWith(AUTO_CONTINUE_MARKER)) return false;
  for (let j = AUTO_CONTINUE_MARKER.length; j < rest.length; j++) {
    const ch = rest[j];
    if (ch !== " " && ch !== "\t" && ch !== "\n" && ch !== "\r") return false;
  }
  return true;
}

export function isSyntheticAutoContinuePrompt(rawUserText: string): boolean {
  const context = rawUserText.lastIndexOf(SESSION_CONTEXT_START);
  if (context < 0 || !rawUserText.endsWith(SESSION_CONTEXT_END)) return false;
  const body = rawUserText.slice(context + SESSION_CONTEXT_START.length, -SESSION_CONTEXT_END.length);
  const firstLine = body.split("\n", 1)[0]?.trim();
  return firstLine === AUTO_CONTINUE_CONTEXT_TAG && visibleGeminiPrompt(rawUserText) === AUTO_CONTINUE_PROMPT;
}

export function visibleGeminiPrompt(text: string): string {
  let out = text.trim();
  // Only the provider wire contains the context, never the ACP transcript.
  const context = out.lastIndexOf(SESSION_CONTEXT_START);
  if (context >= 0 && out.endsWith(SESSION_CONTEXT_END)) {
    out = out.slice(0, context);
  }
  while (true) {
    const next = out
      .replace(TOOL_HINT_RE, "")
      .replace(WORKSPACE_HINT_RE, "")
      .trim();
    if (next === out) return out;
    out = next;
  }
}
