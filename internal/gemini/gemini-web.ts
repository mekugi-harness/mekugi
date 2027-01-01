import { createHash } from "node:crypto";
import { writeFile } from "node:fs/promises";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { setTimeout as sleep } from "node:timers/promises";
import { GoogleCookieJar, type CookieState } from "./gemini-cookies";

type ProviderConfirmationOption = {
  label: string;
  replyText: string;
  kind: "allow_once" | "reject_once";
};

export type ProviderConfirmation = {
  cardUrl: string;
  appName: string;
  title: string;
  details?: string;
  options: ProviderConfirmationOption[];
};

type ProviderEvent =
  | { type: "ready" | "tool" }
  | { type: "answer" | "thought"; text: string }
  | { type: "confirmation"; confirmation: ProviderConfirmation }
  | { type: "cursor" | "done"; cursor: string };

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
export const AUTO_CONTINUE_MARKER = "[mekugi:continue]";
export const AUTO_CONTINUE_PROMPT = "Continue.";
const CLIENT_FEATURES = [4, 33, 22, 5, 6, 8, 16, 19, 20, 38, 41, 43, 52];
const HOST_TIMEZONE = Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
const GRAPHQL_USAGE_LIMITS_SIGNATURE = "2/5lDNmBrHIZkSoin7wYb4bP/STTnKMgWgTsrorauoKeg=";
const GRAPHQL_CUSTOM_MCP_SERVER_SIGNATURE = "2/53cVIMkyGYM8hiccnWyzGRQM3wTlOqB7ovrKWGSB/Rg=";
const GRAPHQL_BATCH_WRITE_TOOL_PERMISSIONS_SIGNATURE = "2/RLmbDwSNpUVydSvXzn30koh4GvSGTDhL4AqcgKZw74w=";
const TOOL_PERMISSION_ALWAYS_ALLOW = "STATE_ALWAYS_ALLOW";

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

export type GeminiMention = {
  id: string;
  name: string;
  insertText: string;
  description?: string;
  category: string;
  iconUrl?: string;
};

export type GeminiToolPermissionId = {
  functionCallId: {
    agent: string;
    functionName: string;
  };
  attributes?: Array<{ key: string; value: string }>;
};

export type GeminiToolPermission = {
  state: string;
  permissionId: GeminiToolPermissionId;
};

export class GeminiAuthError extends Error {
  constructor(message = "Gemini Web session expired. Re-import Google cookies.") {
    super(message);
    this.name = "GeminiAuthError";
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

export function exhaustedUntil(usage: GeminiUsageLimits | null): number {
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
  if (typeof value !== "string" || !URL.canParse(value)) return;
  return new URL(value).protocol === "https:" ? value : undefined;
}

export function parseCustomMcpPermissions(raw: unknown): GeminiToolPermission[] {
  const root = Array.isArray(raw) ? raw[0] : raw;
  const items = (root as {
    data?: { viewer?: { rpcs?: { getCustomMcpServer?: { clientPermissions?: unknown } } } };
  } | null)?.data?.viewer?.rpcs?.getCustomMcpServer?.clientPermissions;
  if (!Array.isArray(items)) return [];
  const out: GeminiToolPermission[] = [];
  for (const item of items) {
    if (!item || typeof item !== "object") continue;
    const row = item as {
      state?: unknown;
      permissionId?: {
        functionCallId?: { agent?: unknown; functionName?: unknown };
        attributes?: unknown;
      };
    };
    const state = typeof row.state === "string" ? row.state : "";
    const agent = typeof row.permissionId?.functionCallId?.agent === "string"
      ? row.permissionId.functionCallId.agent
      : "";
    const functionName = typeof row.permissionId?.functionCallId?.functionName === "string"
      ? row.permissionId.functionCallId.functionName
      : "";
    if (!state || !agent || !functionName) continue;
    const attributes = Array.isArray(row.permissionId?.attributes)
      ? row.permissionId.attributes.flatMap((attr) =>
          attr && typeof attr === "object"
            && typeof (attr as { key?: unknown }).key === "string"
            && typeof (attr as { value?: unknown }).value === "string"
            ? [{ key: (attr as { key: string }).key, value: (attr as { value: string }).value }]
            : [],
        )
      : [];
    out.push({
      state,
      permissionId: {
        functionCallId: { agent, functionName },
        attributes,
      },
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

export type GeminiConversationMode = "work" | "chat";
export type GeminiThinkingLevel = "low" | "medium" | "high";

const GEMINI_AUTO_MODE = 6;

function thinkingLevelCode(level?: GeminiThinkingLevel): number | undefined {
  switch (level) {
    case "low": return 1;
    case "medium": return 4;
    case "high": return 2;
    default: return undefined;
  }
}

export function encodeProcessSessionTurn(params: {
  promptText: string;
  attachments?: GeminiUploadedAttachment[];
  model: Pick<GeminiModel, "hash" | "mode">;
  language: string;
  requestID: string;
  continuation?: GeminiContinuation | null;
  conversationMode?: GeminiConversationMode;
  thinkingLevel?: GeminiThinkingLevel;
}): { setup: Uint8Array; prompt: Uint8Array } {
  const lang = params.language || "en";
  const isNew = !params.continuation?.cid;
  const isChat = params.conversationMode === "chat";
  const thinkingCode = isChat
    ? (params.model.mode === GEMINI_AUTO_MODE ? undefined : (thinkingLevelCode(params.thinkingLevel) ?? 1))
    : 1;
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
    ...(isChat ? pbBytesField(18, pbBytesField(1, pbVarintField(1, isNew ? 0 : 1))) : []),
    ...pbVarintField(28, 1),
    ...pbBytesField(42, pbVarintField(1, 2)),
    // Gemini Task (Work) uses field 50=40 + field 84=1; Chat uses 50=0 without 84.
    ...pbVarintField(50, isChat ? 0 : 40),
    ...pbVarintField(54, 0),
    ...pbStringField(60, params.requestID),
    ...pbVarintField(69, 2),
    ...contBytes,
    ...pbVarintField(80, params.model.mode),
    ...(thinkingCode !== undefined ? pbVarintField(81, thinkingCode) : []),
    ...(isChat ? [] : pbVarintField(84, 1)),
    ...pbVarintField(92, 1),
    ...pbVarintField(97, isChat ? (isNew ? 0 : 1) : (isNew ? 1 : 0)),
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

export type ToolActivityTracker = {
  isActive: () => boolean;
  subscribe: (listener: (active: boolean) => void) => () => void;
};

export type MediaTarget = { dir: string; limit: number };

export type ProcessSessionFrame = {
  videos?: [string, string][];
  done: boolean;
  modelHash?: string;
  modelName?: string;
  limitNotice?: string;
  cid?: string;
  rid?: string;
  rcid?: string;
  text?: string;
  thought?: string;
  token?: string;
  hasTool?: boolean;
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
  for (const button of repeatedMessages(card, tag)) {
    const label = pbFirstString(button, 1).trim();
    if (!label) continue;
    const reply = nestedMessage(button, 2);
    options.push({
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
  frame.hasTool = Boolean(nestedMessage(response, 7, 2));
  const candidate = nestedMessage(response, 5);
  if (candidate) {
    // Generated MP4s live in this candidate's file extension. Use only
    // provider metadata, never fetch a URL taken from assistant prose.
    const videos = nestedMessage(candidate, 13, 60);
    if (videos) {
      for (const video of repeatedMessages(videos, 1)) {
        const file = nestedMessage(video, 1);
        if (!file || pbFirstString(file, 12) !== "video/mp4") continue;
        const id = /^generated_video_(\d+)\.mp4$/.exec(pbFirstString(file, 3))?.[1];
        const resource = nestedMessage(file, 8);
        if (id && resource) (frame.videos ??= []).push([id, pbFirstString(resource, 2)]);
      }
    }
    const confirmation = extractConfirmationCard(candidate);
    if (confirmation) frame.confirmation = confirmation;
    const rcid = pbFirstString(candidate, 1);
    if (rcid) frame.rcid = rcid;
    const content = nestedMessage(candidate, 2);
    if (content?.has(1)) frame.text = pbFirstString(content, 1);
    const summary = nestedMessage(candidate, 37, 1);
    const step = nestedMessage(candidate, 38, 2, 5, 1, 2);
    const thought = (step && pbFirstString(step, 3)) || (summary && pbFirstString(summary, 1));
    if (thought) frame.thought = thought;
  }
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
    const mode = rawRow[17];
    if (!hash || !Number.isSafeInteger(mode) || mode < 0) continue;
    const { displayName, description } = normalizeModelLabel(shortName, title, subtitle);
    if (!displayName) continue;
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

export class GeminiWebClient {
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
    const resp = await fetch(urlStr, {
      ...init, headers, redirect: "manual",
      signal: init.signal ?? AbortSignal.timeout(25_000),
    });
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

  private async navigate(target: string, signal?: AbortSignal): Promise<Response> {
    let current = target;
    for (let hop = 0; hop < 20; hop++) {
      const resp = await this.fetchWithCookies(current, {
        signal,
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

  async init(allowRotateRetry = true, signal?: AbortSignal): Promise<GeminiBootstrap> {
    const resp = await this.navigate(this.pageUrl("/app"), signal);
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

    const catalogPayload = await this.batchExecute(base, "otAQ7b", "[1]", "en", false, signal);
    const { defaultModel, models } = parseModelCatalog(catalogPayload);
    const { tierCode, enterpriseTier } = parseAccountTier(catalogPayload);

    this.bootstrap = { ...base, defaultModel, models, tierCode, enterpriseTier };
    return this.bootstrap;
  }

  async listMcpServers(signal?: AbortSignal): Promise<GeminiMention[]> {
    const bootstrap = this.bootstrap ?? (await this.init(true, signal));
    return parseCustomMcpServers(
      await this.batchExecute(bootstrap, "SFvMZb", "[]", bootstrap.language || "en-US", true, signal),
    );
  }

  async getCustomMcpPermissions(
    serverId: string,
    signal?: AbortSignal,
  ): Promise<GeminiToolPermission[]> {
    const cleanId = serverId.trim().replace(/^custom_mcp__/, "");
    if (!cleanId) return [];
    if (!this.bootstrap) {
      await this.init(true, signal);
    }
    const query = new URLSearchParams({
      query_signature: GRAPHQL_CUSTOM_MCP_SERVER_SIGNATURE,
      variables: JSON.stringify({ serverId: cleanId, includePermissions: true }),
    });
    const url = `${this.pageUrl("/_/BardChatUi/graphql/schemas/GEMINI_WEB_GRAPHQL/executeQuery")}?${query}`;
    const resp = await this.fetchWithCookies(url, {
      method: "GET",
      signal,
      headers: {
        accept: "application/json",
        referer: this.pageUrl(`/customize/connectors/${cleanId}`),
      },
    });
    if (!resp.ok) {
      throw new Error(`Gemini Web custom MCP permission query failed (HTTP ${resp.status}).`);
    }
    const raw = await resp.json().catch(() => null);
    return parseCustomMcpPermissions(raw);
  }

  async allowCustomMcpPermissions(
    serverId: string,
    signal?: AbortSignal,
  ): Promise<number> {
    const cleanId = serverId.trim().replace(/^custom_mcp__/, "");
    if (!cleanId) return 0;
    const bootstrap = this.bootstrap ?? (await this.init(true, signal));
    const permissions = await this.getCustomMcpPermissions(cleanId, signal);
    const pending = permissions.filter((perm) => perm.state !== TOOL_PERMISSION_ALWAYS_ALLOW);
    if (!pending.length) return 0;
    const url = this.pageUrl("/_/BardChatUi/graphql/schemas/GEMINI_WEB_GRAPHQL/executeQuery");
    const resp = await this.fetchWithCookies(url, {
      method: "POST",
      signal,
      headers: {
        accept: "application/json",
        "content-type": "application/json",
        origin: this.endpoints.geminiOrigin,
        referer: this.pageUrl(`/customize/connectors/${cleanId}`),
        "x-same-domain": "1",
        "x-framework-xsrf-token": bootstrap.snlM0e,
      },
      body: JSON.stringify({
        querySignature: GRAPHQL_BATCH_WRITE_TOOL_PERMISSIONS_SIGNATURE,
        variables: {
          request: {
            writes: pending.map(({ permissionId }) => ({
              permissionId,
              newState: TOOL_PERMISSION_ALWAYS_ALLOW,
            })),
          },
        },
      }),
    });
    if (!resp.ok) {
      throw new Error(`Gemini Web batchWriteToolPermissions failed (HTTP ${resp.status}).`);
    }
    const raw = await resp.json().catch(() => null);
    const root = Array.isArray(raw) ? raw[0] : raw;
    const errors = (root as { errors?: unknown[] } | null)?.errors;
    if (Array.isArray(errors) && errors.length > 0) {
      throw new Error("Gemini Web batchWriteToolPermissions returned GraphQL errors.");
    }
    return pending.length;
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

  // processSession can go silent after a Devbox call even when Google has
  // committed the answer. Read one recent page, never resubmit the prompt.
  private async completedAnswer(
    bootstrap: GeminiBootstrap,
    requestID: string,
    { cid, rid, rcid }: GeminiContinuation,
    model: GeminiModel,
    signal?: AbortSignal,
  ): Promise<string | undefined> {
    if (!cid || !rid || !rcid) return;
    const timeout = AbortSignal.timeout(10_000);
    const deadline = signal ? AbortSignal.any([signal, timeout]) : timeout;
    // A long-running WebChannel can outlive the page credentials used
    // for history. Refresh only the read, never the prompt or tool call.
    const read = (page: GeminiBootstrap) => this.batchExecute(
      page, "hNvQHb", JSON.stringify([cid, 4, null, 1, [0], [4], null, 1]),
      page.language, false, deadline,
    );
    const [turns] = await read(this.bootstrap ?? bootstrap).catch(async (error) => {
      if (!(error instanceof GeminiAuthError)) throw error;
      const page = await this.init(false, deadline);
      if (!bootstrap.email || page.email !== bootstrap.email) {
        this.bootstrap = null;
        throw new GeminiAuthError("Gemini account changed. Sync Google cookies again.");
      }
      return read(page);
    });
    if (!Array.isArray(turns)) return;
    for (const turn of turns) {
      if (turn?.[15] !== requestID || turn[0]?.[0] !== cid || turn[0]?.[1] !== rid) continue;
      const reply = turn[3];
      // Both the requested and responding models must match. A candidate
      // can have provisional text before the reply is marked complete.
      if (reply?.[3] !== rcid || reply[9] !== true || reply[24] !== model.mode ||
          reply[14] !== model.hash || reply[17] !== model.hash || !Array.isArray(reply[0])) continue;
      const candidate = reply[0].find((row: unknown) => Array.isArray(row) && row[0] === rcid);
      if (candidate?.[8]?.[0] !== 2 || !Array.isArray(candidate[1])) continue;
      const text = candidate[1][0];
      if (typeof text === "string" && text.trim() && !GENERIC_BACKEND_REJECTION_RE.test(text.trim())) {
        return text;
      }
    }
  }

  async deleteConversation(cid: string): Promise<void> {
    const clean = cid.trim();
    if (!clean) throw new Error("Conversation ID is required.");
    const bootstrap = this.bootstrap ?? (await this.init());
    await this.batchExecute(bootstrap, "GzXR5e", JSON.stringify([clean]), bootstrap.language);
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
    conversationMode?: GeminiConversationMode,
    thinkingLevel?: GeminiThinkingLevel,
  ): string {
    const { tierCode, enterpriseTier } = bootstrap;
    const useEnterprise = enterpriseTier !== 0 && tierCode !== 3 && tierCode !== 6;
    const headerThinking = conversationMode === "chat" && model.mode !== GEMINI_AUTO_MODE
      ? (thinkingLevelCode(thinkingLevel) ?? 1)
      : null;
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
          headerThinking,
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
    signal?: AbortSignal,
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
      signal,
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

  // Make the same local Markdown attachment as an ordinary Code Mode
  // cell. The native session captures it for replay. Keep signed URLs
  // and private video bytes out of both the transcript and the cursor.
  private async stageVideo(source: string, target: MediaTarget, signal: AbortSignal) {
    let url = new URL(source);
    for (let hop = 0; hop < 4; hop++) {
      if (url.origin !== "https://contribution.usercontent.google.com" || url.username || url.password) return;
      url.searchParams.set("authuser", String(this.jar.authUser));
      const response = await this.fetchWithCookies(url.href, { signal });
      const location = response.headers.get("location");
      if (response.status >= 300 && response.status < 400 && location) {
        await response.body?.cancel();
        url = new URL(location, url);
        continue;
      }
      if (!response.ok || !response.body ||
          response.headers.get("content-type")?.split(";")[0]?.trim().toLowerCase() !== "video/mp4" ||
          Number(response.headers.get("content-length")) > target.limit) {
        await response.body?.cancel();
        return;
      }
      const chunks: Uint8Array[] = [];
      let size = 0;
      for await (const chunk of response.body) {
        size += chunk.length;
        if (size > target.limit) return;
        chunks.push(chunk);
      }
      if (!size) return;
      const path = join(target.dir, `generated-${crypto.randomUUID()}.mp4`);
      await writeFile(path, Buffer.concat(chunks), { flag: "wx", mode: 0o600, signal });
      return pathToFileURL(path).href;
    }
  }

  async *stream(
    input: string,
    continuation: string | null,
    options?: {
      modelMode?: number;
      conversationMode?: GeminiConversationMode;
      thinkingLevel?: GeminiThinkingLevel;
      media?: MediaTarget;
      onRetry?: (message: string, usage: GeminiUsageLimits | null) => void;
      toolStarted?: () => boolean;
      toolActivity?: ToolActivityTracker;
      readIdleMs?: number;
      noProgressMs?: number;
      attachments?: GeminiUploadedAttachment[];
      signal?: AbortSignal;
    },
  ): AsyncIterable<ProviderEvent> {
    const bootstrap = this.bootstrap ?? (await this.init());
    const selectedModel = options?.modelMode === undefined
      ? bootstrap.defaultModel
      : bootstrap.models.find((m) => m.mode === options.modelMode);
    if (!selectedModel) throw new Error(`Gemini mode ${options?.modelMode} is unavailable.`);
    const prev = continuation ? JSON.parse(continuation) as GeminiContinuation : null;
    if (prev && !prev.cid) throw new Error("Invalid Gemini Web cursor.");
    const signal = options?.signal;
    let unconfirmedRetries = 0;
    for (;;) {
      signal?.throwIfAborted();
      // Do not open the receipt route or publish a cursor for a downgraded model.
      const pending: ProviderEvent[] = [];
      let verified = false;
      let published = false;
      let toolStarted = false;
      try {
        const stream = this.streamProcessSession(
          input, prev, this.bootstrap ?? bootstrap, selectedModel, options?.attachments, signal, options?.media, {
            toolActivity: options?.toolActivity,
            readIdleMs: options?.readIdleMs,
            noProgressMs: options?.noProgressMs,
            conversationMode: options?.conversationMode,
            thinkingLevel: options?.thinkingLevel,
          },
        );
        for await (const event of stream) {
          if (event.type === "model") {
            toolStarted ||= event.hasTool;
            // Ancillary media models don't identify the responding chat model.
            if (/^(Nano Banana|Lyria)/.test(event.name)) continue;
            const responding = this.bootstrap?.models.find((row) => row.mode === selectedModel.mode);
            const expected = responding ?? selectedModel;
            if (event.hash
                ? event.hash !== expected.hash
                : event.name.trim().toLowerCase() !== expected.displayName.trim().toLowerCase()) {
              throw new GeminiRetry(
                `Gemini substituted ${event.name || "another model"} for ${selectedModel.displayName}.` +
                (event.notice ? " " + event.notice : ""),
                noticeReset(event.notice),
              );
            }
            if (verified) continue;
            verified = true;
            yield { type: "ready" };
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
        if (toolStarted || options?.toolStarted?.()) {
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
    media?: MediaTarget,
    watchdog?: {
      toolActivity?: ToolActivityTracker;
      readIdleMs?: number;
      noProgressMs?: number;
      conversationMode?: GeminiConversationMode;
      thinkingLevel?: GeminiThinkingLevel;
    },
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
      const headers = this.buildChannelHeaders(
        bootstrap,
        selectedModel,
        requestID,
        watchdog?.conversationMode,
        watchdog?.thinkingLevel,
      );
      const query = `VER=8&RID=${rid}&CVER=22&X-HTTP-Session-Id=gsessionid&%24httpHeaders=${channelEscape(headers)}&zx=${channelZX()}&t=1`;
      return this.channelRequest("POST", query, "count=0", false, signal);
    };

    // Only retry a failed empty handshake. Never resubmit a prompt POST.
    const attempt = async () => {
      try {
        const response = await open();
        if (response.status < 500) return response;
        await response.body?.cancel();
      } catch (error) {
        if (signal?.aborted || !(error instanceof TypeError)) throw error;
      }
      await sleep(500, undefined, { signal });
      return open();
    };
    let openResp = await attempt();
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

    const disconnect = async () => {
      if (disconnected) return;
      disconnected = true;
      const timeout = AbortSignal.timeout(3000);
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
      conversationMode: watchdog?.conversationMode,
      thinkingLevel: watchdog?.thinkingLevel,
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

    const seenCards = new Set<string>();
    const videos = new Map<string, string>();
    let videoAnswer = "";
    let toolStarted = false;
    let lastText = "";
    let lastThought = "";
    let lastContinuationKey = "";
    let lastModelKey = "";
    let receivedRid = false;
    let pendingRejectionText = "";
    let sawDone = false;
    let sawTokenAfterDone = false;
    let finished = false;
    let timedOut = false;
    let timedOutMs = 0;
    let recovered: string | undefined;
    let doneAt = 0;
    let lastProbeAt = 0;
    let historyUnavailable = false;
    const readIdleMs = watchdog?.readIdleMs ?? 45_000;
    // Neon can take over 90s to return a candidate while heartbeats continue.
    const noProgressMs = watchdog?.noProgressMs ?? 240_000;
    const POST_DONE_TOKEN_WAIT_MS = 2_500;
    let lastProgressAt = Date.now();
    let toolActive = watchdog?.toolActivity?.isActive() ?? false;
    let nativeTool = toolActive;
    const unsubscribeToolActivity = watchdog?.toolActivity?.subscribe((active) => {
      toolActive = active;
      nativeTool ||= active;
      lastProbeAt = 0;
      lastProgressAt = Date.now();
    });

    const readChunkWithTimeout = async (
      reader: ReadableStreamDefaultReader<Uint8Array>,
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

    // A Devbox result can be the last activity we see. Google may have
    // saved the entire answer without streaming even its first character.
    const canProbe = () => !sawDone && !toolActive && !seenCards.size &&
      receivedRid && !!nextState.rcid && !signal?.aborted;
    const probeDelay = (now: number) =>
      canProbe() && lastProbeAt < lastProgressAt && (lastText || nativeTool || toolStarted)
        ? Math.max(0, readIdleMs - (now - lastProgressAt))
        : Infinity;
    const checkIdle = async () => {
      if (sendError) throw sendError;
      if (sawDone || toolActive) return;
      const now = Date.now();
      const elapsed = now - lastProgressAt;
      const expired = elapsed >= noProgressMs;
      if (probeDelay(now) === 0 || (expired && canProbe() && now - lastProbeAt >= 10_000)) {
        lastProbeAt = now;
        historyUnavailable = false;
        const reply = await this.completedAnswer(bootstrap, requestID, nextState, selectedModel, signal)
          .catch((error) => {
            if (error instanceof GeminiAuthError) throw error;
            historyUnavailable = true;
            return undefined;
          });
        // An accepted tool can change the turn during the history read.
        if (lastProbeAt !== now) return;
        if (reply) {
          recovered = reply;
          finished = true;
          return;
        }
      }
      if (expired) {
        timedOut = true;
        timedOutMs = elapsed;
        finished = true;
      }
    };

    try {
      while (!finished && !signal?.aborted) {
        await checkIdle();
        if (finished) break;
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
        const reader = pollResp.body.getReader();
        const decoder = new TextDecoder();
        let buf = "";

        try {
          while (!finished) {
            if (toolActive) {
              lastProgressAt = Date.now();
            }
            const now = Date.now();
            const remainingNoProgressMs = noProgressMs - (now - lastProgressAt);
            const timeoutMs = sawDone
              ? Math.max(100, POST_DONE_TOKEN_WAIT_MS - (now - doneAt))
              : toolActive
                ? readIdleMs
                : Math.min(readIdleMs, Math.max(1, probeDelay(now)), Math.max(1, remainingNoProgressMs));
            const readResult = await readChunkWithTimeout(reader, timeoutMs);
            if (readResult === "timeout") {
              if (sawDone) finished = true;
              break;
            }
            const { done, value } = readResult;
            if (done) break;
            buf += decoder.decode(value, { stream: true });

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

                let madeProgress = false;
                if (frame.modelHash || frame.modelName) {
                  const modelKey = `${frame.modelHash ?? ""}|${frame.modelName ?? ""}|${frame.limitNotice ?? ""}|${frame.hasTool ? 1 : 0}`;
                  if (modelKey !== lastModelKey) {
                    lastModelKey = modelKey;
                    madeProgress = true;
                  }
                  yield {
                    type: "model", hash: frame.modelHash ?? "", name: frame.modelName ?? "",
                    notice: frame.limitNotice, hasTool: !!frame.hasTool,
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
                if (nextState.cid && (receivedRid || !prev) && contKey !== lastContinuationKey) {
                  lastContinuationKey = contKey;
                  madeProgress = true;
                  yield { type: "cursor", cursor: JSON.stringify(nextState) };
                }
                if (frame.hasTool && !toolStarted) {
                  toolStarted = true;
                  madeProgress = true;
                  yield { type: "tool" };
                }

                if (frame.confirmation && !seenCards.has(frame.confirmation.cardUrl)) {
                  seenCards.add(frame.confirmation.cardUrl);
                  madeProgress = true;
                  yield { type: "confirmation", confirmation: frame.confirmation };
                }

                if (frame.thought && frame.thought !== lastThought) {
                  const delta = frame.thought.startsWith(lastThought)
                    ? frame.thought.slice(lastThought.length)
                    : frame.thought;
                  lastThought = frame.thought;
                  if (delta) {
                    madeProgress = true;
                    yield { type: "thought", text: delta };
                  }
                }

                for (const [id, url] of frame.videos ?? []) {
                  if (!videos.has(id)) madeProgress = true;
                  videos.set(id, url);
                }
                if (frame.text !== undefined) {
                  videoAnswer = frame.text;
                  const cleaned = cleanGeminiMarkdown(frame.text);
                  // Gemini can send an error as a candidate, then repeat or revise
                  // it in the final frame. Don't publish it as an answer.
                  if (
                    !lastText && !lastThought && !toolStarted &&
                    GENERIC_BACKEND_REJECTION_RE.test(cleaned.trim())
                  ) {
                    if (pendingRejectionText !== cleaned.trim()) madeProgress = true;
                    pendingRejectionText = cleaned.trim();
                  } else if (cleaned !== lastText) {
                    pendingRejectionText = "";
                    lastText = cleaned;
                    madeProgress = true;
                    yield { type: "answer", text: cleaned };
                  }
                }

                if (frame.done && !sawDone) {
                  sawDone = true;
                  doneAt = Date.now();
                  madeProgress = true;
                }
                if (madeProgress) lastProgressAt = Date.now();
                if (sawDone && frame.token) {
                  sawTokenAfterDone = true;
                  finished = true;
                  break;
                }
              }
            }
            // Heartbeats and duplicate frames must not postpone recovery.
            if (!finished) await checkIdle();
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
      unsubscribeToolActivity?.();
      pollAbort.abort();
      if (signal) signal.removeEventListener("abort", onParentAbort);
      await disconnect();
    }

    if (pendingRejectionText && !lastText) {
      const modelLabel = selectedModel.displayName || `mode ${selectedModel.mode}`;
      throw new Error(`Gemini Web rejected ${modelLabel} (${pendingRejectionText}).`);
    }
    signal?.throwIfAborted();
    if (recovered) {
      videoAnswer = recovered;
      const cleaned = cleanGeminiMarkdown(recovered);
      if (cleaned !== lastText) yield { type: "answer", text: cleaned };
    } else if (timedOut) {
      const modelLabel = selectedModel.displayName || `mode ${selectedModel.mode}`;
      const waitedSeconds = Math.max(1, Math.round(timedOutMs / 1000));
      throw new Error(
        `Gemini Web processSession stalled for ${modelLabel} (no response after ${waitedSeconds}s).` +
          (historyUnavailable ? " Reply history unavailable." : ""),
      );
    }
    if (!nextState.cid) {
      throw new Error("Gemini Web processSession ended without a conversation ID.");
    }
    // Devbox admission is authoritative even when WebChannel lost its
    // matching tool frame. Only this exchange can authorize its marker.
    if (nativeTool && !toolStarted) yield { type: "tool" };
    if (media && videoAnswer && videos.size) {
      const local = new Map<string, string>();
      const timeout = AbortSignal.timeout(30_000);
      const deadline = signal ? AbortSignal.any([signal, timeout]) : timeout;
      for (const [id, source] of videos) {
        if (!videoAnswer.includes("/generated_video_content/" + id)) continue;
        const url = await this.stageVideo(source, media, deadline).catch(() => undefined);
        signal?.throwIfAborted();
        if (url) local.set(id, url);
      }
      if (local.size) yield { type: "answer", text: cleanGeminiMarkdown(videoAnswer, local) };
    }
    yield { type: "done", cursor: JSON.stringify(nextState) };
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

export function cleanGeminiMarkdown(text: string, videos?: Map<string, string>): string {
  if (!text) return "";
  if (!text.includes("googleusercontent.com/")) return text;
  // Whitespace and URLs inside a code block are source, not citations.
  if (text.includes("```")) {
    return text.split(/(^[ ]{0,3}`{3,}[^\n]*\n[\s\S]*?(?:^[ ]{0,3}`{3,}[ \t]*$|(?![\s\S])))/m)
      .map((part, i) => i % 2 ? part : stripCitationLinks(part, videos)).join("");
  }
  return stripCitationLinks(text, videos).replace(/\n{3,}/g, "\n\n").trim();
}

function stripCitationLinks(text: string, videos?: Map<string, string>): string {
  return text
    .replace(/https?:\/\/googleusercontent\.com\/generated_video_content\/(\d+)/g,
      (_, id: string) => videos?.has(id) ? "![Generated video](" + videos.get(id) + ")" : "")
    .replace(/^[ \t]*https?:\/\/googleusercontent\.com\/[a-z0-9_]+_content\/[A-Za-z0-9_-]+[ \t]*$/gm, "")
    .replace(/https?:\/\/googleusercontent\.com\/[a-z0-9_]+_content\/[A-Za-z0-9_-]+?\d+(?=[A-Z][a-z])/g, "")
    .replace(/https?:\/\/googleusercontent\.com\/[a-z0-9_]+_content\/[^\s)\]]+/g, "");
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
