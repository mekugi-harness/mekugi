import { randomBytes } from "node:crypto";
import { mkdir, open, readFile, rename, rm } from "node:fs/promises";
import { dirname, join } from "node:path";

export type StoredCookie = {
  name: string;
  value: string;
  domain: string;
  path: string;
  expires?: number;
  hostOnly?: boolean;
  httpOnly?: boolean;
  secure?: boolean;
  sameSite?: string;
};

export type CookieState = {
  authUser: number;
  cookies: StoredCookie[];
};

export type StoredGeminiAccount = {
  id: string;
  email: string;
  state: CookieState;
  updatedAt: number;
};

type MultiAccountFilePayload = {
  version: 2;
  accounts: StoredGeminiAccount[];
};

export function isGoogleDomain(domain: string): boolean {
  const clean = domain.trim().toLowerCase().replace(/^\./, "");
  return clean === "google.com" || clean.endsWith(".google.com");
}

function cookieKey(c: Pick<StoredCookie, "domain" | "path" | "name">): string {
  return `${c.domain.toLowerCase()}|:${c.path || "/"}|:${c.name}`;
}

function isCurlCommand(text: string): boolean {
  return /^curl\s+/i.test(text);
}

function extractCurlCookie(text: string): string {
  const joined = text.replace(/\\\r?\n/g, " ");
  const patterns = [
    /(?:^|\s)(?:-H|--header)\s+['"]cookie:\s*([^'"]+)['"]/i,
    /(?:^|\s)(?:-b|--cookie)\s+['"]([^'"]+)['"]/i,
  ];
  for (const pattern of patterns) {
    const match = joined.match(pattern);
    if (match?.[1]) return match[1];
  }
  throw new Error("Could not find a Cookie header or -b flag in the cURL command.");
}

function parseCookieHeader(raw: string): StoredCookie[] {
  let header = raw
    .trim()
    .replace(/^['"]|['"]$/g, "")
    .trim();
  if (/^cookie:/i.test(header)) {
    header = header.slice("cookie:".length).trim();
  }
  const seen = new Set<string>();
  const out: StoredCookie[] = [];
  for (const part of header.split(/[;\r\n]+/)) {
    const item = part.trim();
    if (!item) continue;
    const eq = item.indexOf("=");
    if (eq <= 0) throw new Error(`Invalid cookie entry: ${item.slice(0, 32)}`);
    const name = item.slice(0, eq).trim();
    const value = item.slice(eq + 1).trim();
    if (!value || seen.has(name)) continue;
    seen.add(name);
    const domain =
      name.startsWith("__Host-") || name === "OSID" || name === "__Secure-OSID"
        ? "gemini.google.com"
        : ".google.com";
    out.push({ name, value, domain, path: "/", secure: true });
  }
  return out;
}

type JsonCookie = {
  name?: string;
  value?: string;
  domain?: string;
  path?: string;
  expires?: number;
  expirationDate?: number;
  hostOnly?: boolean;
  httpOnly?: boolean;
  secure?: boolean;
  sameSite?: string;
};

function parseCookieJSON(raw: string): StoredCookie[] {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new Error("Invalid cookie JSON.");
  }
  const list: JsonCookie[] = Array.isArray(parsed)
    ? parsed
    : parsed &&
        typeof parsed === "object" &&
        Array.isArray((parsed as { cookies?: unknown }).cookies)
      ? (parsed as { cookies: JsonCookie[] }).cookies
      : (() => {
          throw new Error(
            "Cookie JSON must be an array or a storage-state object with a cookies array.",
          );
        })();

  const out: StoredCookie[] = [];
  for (const item of list) {
    if (!item?.name || !item?.value || !item?.domain || !isGoogleDomain(item.domain)) continue;
    out.push({
      name: item.name,
      value: item.value,
      domain: item.domain,
      path: item.path || "/",
      expires: typeof item.expires === "number" ? item.expires : item.expirationDate,
      ...(typeof item.hostOnly === "boolean" ? { hostOnly: item.hostOnly } : {}),
      httpOnly: Boolean(item.httpOnly),
      secure: item.secure ?? true,
      sameSite: item.sameSite,
    });
  }
  return out;
}

function parseCookieTable(raw: string): StoredCookie[] {
  const out: StoredCookie[] = [];
  const lines = raw.replace(/\r\n/g, "\n").split("\n");
  for (let i = 0; i < lines.length; i++) {
    let line = lines[i] ?? "";
    const httpOnlyPrefix = line.startsWith("#HttpOnly_");
    if (httpOnlyPrefix) line = line.slice("#HttpOnly_".length);
    if (!line.trim() || line.startsWith("#")) continue;
    const fields = line.split("\t");
    let cookie: StoredCookie;
    if (fields.length >= 7 && (fields[1] === "TRUE" || fields[1] === "FALSE")) {
      const expires = Number(fields[4]);
      cookie = {
        domain: fields[0]!,
        path: fields[2] || "/",
        secure: fields[3]?.toUpperCase() === "TRUE",
        expires: Number.isFinite(expires) ? expires : undefined,
        name: fields[5]!,
        value: fields[6]!,
        httpOnly: httpOnlyPrefix,
      };
    } else if (fields.length >= 4) {
      const expiresMs = fields[4] ? Date.parse(fields[4]) : NaN;
      cookie = {
        name: fields[0]!,
        value: fields[1]!,
        domain: fields[2]!,
        path: fields[3] || "/",
        expires: Number.isFinite(expiresMs) ? Math.floor(expiresMs / 1000) : undefined,
        httpOnly: (fields[6] ?? "").trim() === "✓",
        secure: (fields[7] ?? "").trim() === "✓",
      };
    } else {
      throw new Error(`Unrecognized cookie table row on line ${i + 1}.`);
    }
    if (!cookie.name || !cookie.value || !isGoogleDomain(cookie.domain)) continue;
    out.push(cookie);
  }
  return out;
}

export function parseGoogleCookies(input: string): StoredCookie[] {
  const text = input.replace(/^\uFEFF/, "").trim();
  if (!text) throw new Error("Paste Google session cookies to import.");
  let cookies: StoredCookie[];
  if (isCurlCommand(text)) {
    cookies = parseCookieHeader(extractCurlCookie(text));
  } else if (text.startsWith("[") || text.startsWith("{")) {
    cookies = parseCookieJSON(text);
  } else if (text.includes("\t")) {
    cookies = parseCookieTable(text);
  } else {
    cookies = parseCookieHeader(text);
  }
  const names = new Set(cookies.map((c) => c.name));
  for (const required of ["SAPISID", "__Secure-1PSID"]) {
    if (!names.has(required)) {
      throw new Error(`Missing required Google cookie: ${required}`);
    }
  }
  return cookies;
}

export class GoogleCookieJar {
  private map = new Map<string, StoredCookie>();
  public authUser: number;

  constructor(state?: CookieState) {
    this.authUser = state?.authUser ?? 0;
    if (state?.cookies) {
      for (const c of state.cookies) {
        this.map.set(cookieKey(c), { ...c });
      }
    }
  }

  all(): StoredCookie[] {
    return [...this.map.values()];
  }

  state(): CookieState {
    return { authUser: this.authUser, cookies: this.all() };
  }

  getValue(name: string): string {
    for (const domain of [".google.com", "google.com", "gemini.google.com"]) {
      const hit = this.map.get(cookieKey({ domain, path: "/", name }));
      if (hit?.value) return hit.value;
    }
    for (const cookie of this.map.values()) {
      if (cookie.name === name && cookie.value) return cookie.value;
    }
    return "";
  }

  headerFor(targetUrl: URL): string {
    const host = targetUrl.hostname.toLowerCase();
    const path = targetUrl.pathname || "/";
    const now = Date.now() / 1000;
    const matched: StoredCookie[] = [];
    for (const c of this.map.values()) {
      if (c.expires && c.expires > 0 && c.expires < now) continue;
      const cd = c.domain.toLowerCase();
      const domainMatch = c.hostOnly
        ? host === cd.replace(/^\./, "")
        : cd.startsWith(".")
          ? host === cd.slice(1) || host.endsWith(cd)
          : host === cd || host.endsWith("." + cd);
      if (!domainMatch) continue;
      const cp = c.path || "/";
      if (!path.startsWith(cp)) continue;
      matched.push(c);
    }
    matched.sort((a, b) => b.path.length - a.path.length || b.domain.length - a.domain.length);
    const seen = new Set<string>();
    const pairs: string[] = [];
    for (const c of matched) {
      if (seen.has(c.name)) continue;
      seen.add(c.name);
      pairs.push(`${c.name}=${c.value}`);
    }
    return pairs.join("; ");
  }

  absorbResponse(requestUrl: URL, headers: Headers): boolean {
    const setCookies: string[] =
      typeof (headers as Headers & { getSetCookie?: () => string[] }).getSetCookie === "function"
        ? (headers as Headers & { getSetCookie: () => string[] }).getSetCookie()
        : headers.get("set-cookie")
          ? [headers.get("set-cookie")!]
          : [];
    let changed = false;
    for (const line of setCookies) {
      const parts = line
        .split(";")
        .map((p) => p.trim())
        .filter(Boolean);
      if (!parts.length) continue;
      const eq = parts[0]!.indexOf("=");
      if (eq <= 0) continue;
      const name = parts[0]!.slice(0, eq).trim();
      const value = parts[0]!.slice(eq + 1).trim();
      let domain = requestUrl.hostname.toLowerCase();
      let path = "/";
      let expires: number | undefined;
      let httpOnly = false;
      let secure = false;
      let deleteCookie = value === "";
      for (const attr of parts.slice(1)) {
        const idx = attr.indexOf("=");
        const k = (idx >= 0 ? attr.slice(0, idx) : attr).trim().toLowerCase();
        const v = idx >= 0 ? attr.slice(idx + 1).trim() : "";
        if (k === "domain" && v)
          domain = v.startsWith(".") ? v.toLowerCase() : "." + v.toLowerCase();
        else if (k === "path" && v) path = v;
        else if (k === "max-age") {
          const secs = Number(v);
          if (Number.isFinite(secs)) {
            if (secs <= 0) deleteCookie = true;
            else expires = Math.floor(Date.now() / 1000) + secs;
          }
        } else if (k === "expires" && v) {
          const ms = Date.parse(v);
          if (Number.isFinite(ms)) {
            expires = Math.floor(ms / 1000);
            if (ms <= Date.now()) deleteCookie = true;
          }
        } else if (k === "httponly") httpOnly = true;
        else if (k === "secure") secure = true;
      }
      if (!isGoogleDomain(domain)) continue;
      const key = cookieKey({ domain, path, name });
      const altKey = domain.startsWith(".")
        ? cookieKey({ domain: domain.slice(1), path, name })
        : null;
      if (deleteCookie) {
        if (this.map.delete(key)) changed = true;
        if (altKey && this.map.delete(altKey)) changed = true;
      } else {
        if (altKey && this.map.delete(altKey)) changed = true;
        const prev = this.map.get(key);
        if (!prev || prev.value !== value || prev.expires !== expires) {
          this.map.set(key, { name, value, domain, path, expires, httpOnly, secure });
          changed = true;
        }
      }
    }
    return changed;
  }
}

function cloneCookieState(state: CookieState): CookieState {
  return {
    authUser: state.authUser,
    cookies: state.cookies.map((cookie) => ({ ...cookie })),
  };
}

// Mirror collectionStore.writeFileLocked (mekugi-webui/store.go): 0700 dir,
// 0600 temp file in the same directory, fsync, close, then atomic rename.
export async function writeJsonFileAtomic(filePath: string, payload: unknown): Promise<void> {
  const dir = dirname(filePath);
  await mkdir(dir, { recursive: true, mode: 0o700 });
  const data = JSON.stringify(payload, null, 2) + "\n";
  const tmpPath = join(dir, `.gemini-${randomBytes(8).toString("hex")}.tmp`);
  let handle: Awaited<ReturnType<typeof open>> | undefined;
  let renamed = false;
  try {
    handle = await open(tmpPath, "wx", 0o600);
    await handle.chmod(0o600);
    await handle.writeFile(data, "utf8");
    await handle.sync();
    await handle.close();
    handle = undefined;
    await rename(tmpPath, filePath);
    renamed = true;
  } finally {
    if (handle) await handle.close().catch(() => {});
    if (!renamed) await rm(tmpPath, { force: true }).catch(() => {});
  }
}

// Promise-based FIFO serializer for private JSON file stores.
export class SerialQueue {
  private queue: Promise<void> = Promise.resolve();

  run<T>(op: () => Promise<T>): Promise<T> {
    const next = this.queue.then(op, op);
    this.queue = next.then(
      () => {},
      () => {},
    );
    return next;
  }
}

function cloneStoredAccount(acc: StoredGeminiAccount): StoredGeminiAccount {
  return {
    id: acc.id,
    email: acc.email,
    state: cloneCookieState(acc.state),
    updatedAt: acc.updatedAt,
  };
}

async function readMultiAccountFile(filePath: string): Promise<StoredGeminiAccount[]> {
  try {
    const raw = await readFile(filePath, "utf8");
    if (!raw.trim()) return [];
    const parsed = JSON.parse(raw) as Partial<MultiAccountFilePayload & CookieState>;
    if (parsed.version === 2 && Array.isArray(parsed.accounts)) {
      return parsed.accounts
        .filter(
          (a): a is StoredGeminiAccount =>
            Boolean(a) &&
            typeof a.id === "string" &&
            Boolean(a.id) &&
            Boolean(a.state) &&
            Array.isArray(a.state.cookies) &&
            a.state.cookies.length > 0,
        )
        .map((a) =>
          cloneStoredAccount({
            id: a.id,
            email: typeof a.email === "string" ? a.email : "",
            state: {
              authUser: typeof a.state.authUser === "number" ? a.state.authUser : 0,
              cookies: a.state.cookies,
            },
            updatedAt: typeof a.updatedAt === "number" ? a.updatedAt : Date.now(),
          }),
        );
    }
    if (Array.isArray(parsed.cookies) && parsed.cookies.length > 0) {
      return [
        {
          id: "legacy",
          email: "",
          state: {
            authUser: typeof parsed.authUser === "number" ? parsed.authUser : 0,
            cookies: parsed.cookies.map((c) => ({ ...c })),
          },
          updatedAt: Date.now(),
        },
      ];
    }
    const cookies = parseGoogleCookies(raw);
    return [
      {
        id: "legacy",
        email: "",
        state: { authUser: 0, cookies },
        updatedAt: Date.now(),
      },
    ];
  } catch (err) {
    if ((err as NodeJS.ErrnoException)?.code === "ENOENT") return [];
    throw err;
  }
}

// Serialized multi-account private-JSON cookie store with transparent v1 migration.
export class MultiAccountCookieStore {
  private readonly serial = new SerialQueue();
  private memory: StoredGeminiAccount[] = [];
  private loaded = false;

  constructor(private readonly filePath: string = "") {}

  private async ensureLoaded(): Promise<void> {
    if (this.loaded) return;
    if (this.filePath) this.memory = await readMultiAccountFile(this.filePath);
    this.loaded = true;
  }

  private async persist(): Promise<void> {
    if (!this.filePath) return;
    if (this.memory.length === 0) {
      await rm(this.filePath, { force: true });
      return;
    }
    const payload: MultiAccountFilePayload = {
      version: 2,
      accounts: this.memory,
    };
    await writeJsonFileAtomic(this.filePath, payload);
  }

  loadAll(): Promise<StoredGeminiAccount[]> {
    return this.serial.run(async () => {
      if (this.filePath) {
        this.memory = await readMultiAccountFile(this.filePath);
        this.loaded = true;
      }
      return this.memory.map(cloneStoredAccount);
    });
  }

  upsertAccount(account: StoredGeminiAccount): Promise<void> {
    const snapshot = cloneStoredAccount(account);
    return this.serial.run(async () => {
      await this.ensureLoaded();
      const normEmail = snapshot.email.trim().toLowerCase();
      this.memory = this.memory.filter((existing) => {
        if (existing.id === snapshot.id) return false;
        if (normEmail && existing.email.trim().toLowerCase() === normEmail) return false;
        if (existing.id === "legacy" && snapshot.id !== "legacy") return false;
        return true;
      });
      this.memory.push(snapshot);
      await this.persist();
    });
  }

  updateAccountState(id: string, state: CookieState): Promise<void> {
    const snapshot = cloneCookieState(state);
    return this.serial.run(async () => {
      await this.ensureLoaded();
      const idx = this.memory.findIndex((a) => a.id === id);
      if (idx < 0) return;
      this.memory[idx] = {
        ...this.memory[idx]!,
        state: snapshot,
        updatedAt: Date.now(),
      };
      await this.persist();
    });
  }

  removeAccount(id: string): Promise<void> {
    return this.serial.run(async () => {
      await this.ensureLoaded();
      this.memory = this.memory.filter((a) => a.id !== id);
      await this.persist();
    });
  }

  clear(): Promise<void> {
    return this.serial.run(async () => {
      this.memory = [];
      this.loaded = true;
      if (this.filePath) {
        await rm(this.filePath, { force: true });
      }
    });
  }
}
