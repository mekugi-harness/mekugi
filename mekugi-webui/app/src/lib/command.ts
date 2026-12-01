import type { LineRange } from "./detail-link";
import type { ThreadItem, Value } from "./protocol";

type CommandItem = Extract<ThreadItem, { type: "commandExecution" }>;

const KNOWN_EXTENSIONLESS_FILES = new Set([
  "BUILD",
  "Dockerfile",
  "Gemfile",
  "Justfile",
  "LICENSE",
  "Makefile",
  "Procfile",
  "README",
  "Rakefile",
  "Vagrantfile",
  "WORKSPACE",
  "justfile",
]);

const KNOWN_DOTFILES = new Set([
  ".dockerignore",
  ".editorconfig",
  ".env",
  ".eslintrc",
  ".gitattributes",
  ".gitignore",
  ".gitmodules",
  ".node-version",
  ".npmrc",
  ".nvmrc",
  ".prettierrc",
  ".python-version",
  ".tool-versions",
]);

function normalizePosix(input: string): string {
  const absolute = input.startsWith("/");
  const parts: string[] = [];
  for (const segment of input.split("/")) {
    if (!segment || segment === ".") continue;
    if (segment === "..") {
      if (parts.length && parts.at(-1) !== "..") parts.pop();
      else if (!absolute) parts.push("..");
    } else {
      parts.push(segment);
    }
  }
  return (absolute ? "/" : "") + parts.join("/") || (absolute ? "/" : ".");
}

export function parseCommandLineRange(raw: string): LineRange | undefined {
  const match = /^([1-9]\d*)(?:[:-]([1-9]\d*))?$/.exec(raw.trim());
  if (!match) return undefined;
  const first = Number(match[1]);
  const last = match[2] ? Number(match[2]) : first;
  if (!Number.isSafeInteger(first) || !Number.isSafeInteger(last) || last < first) {
    return undefined;
  }
  return { first, last };
}

export function resolveCommandPath(target: string, workdir?: string, workspace?: string): string {
  if (!target) return "";
  if (target.startsWith("/")) return normalizePosix(target);
  const rawWorkdir = workdir?.trim() ?? "";
  const rawWorkspace = workspace?.trim() ?? "";
  let base = "";
  if (rawWorkdir) {
    base =
      !rawWorkdir.startsWith("/") && rawWorkspace ? `${rawWorkspace}/${rawWorkdir}` : rawWorkdir;
  } else if (rawWorkspace) {
    base = rawWorkspace;
  }
  return base ? normalizePosix(`${base}/${target}`) : normalizePosix(target);
}

export function isAddressableCommandTarget(
  target: string,
  verb: string,
  nonFile = false,
  inSavedDiff = false,
): boolean {
  if (nonFile || verb === "Skill") return false;
  if (!target || !target.trim() || /[\0\r\n]/.test(target)) return false;
  if (
    target === "-" ||
    target.startsWith("-") ||
    target.startsWith("#") ||
    target.startsWith("?") ||
    target.includes("://")
  ) {
    return false;
  }
  if (
    target === "." ||
    target === ".." ||
    target.endsWith("/") ||
    target.endsWith("/.") ||
    target.endsWith("/..")
  ) {
    return false;
  }
  if (/[*?]/.test(target) || /\[[^\]]+\]/.test(target)) return false;
  if (inSavedDiff) return true;
  if (verb === "Search" || verb === "List") {
    const base = target.slice(target.lastIndexOf("/") + 1);
    if (!base) return false;
    if (KNOWN_EXTENSIONLESS_FILES.has(base) || KNOWN_DOTFILES.has(base)) return true;
    const dot = base.lastIndexOf(".");
    return dot > 0 && dot < base.length - 1;
  }
  return true;
}

function isNonFileReadSegment(segment: string, verb: string): boolean {
  if (verb === "Skill") return true;
  if (verb === "Inspect" && /^\s*command\s+-v\b/.test(segment)) return true;
  if (verb === "Read" && /^\s*(?:\S+\/)?msymbol\b/.test(segment)) return true;
  return false;
}

// Inline previews retain the last five nonblank lines, up to 512 UTF-8 bytes
// each. Details reads the complete aggregate, including lines clipped here.
const encoder = new TextEncoder();
const decoder = new TextDecoder();
function commandTail(output: string): Pick<Value, "tail" | "tailOmitted" | "tailClipped"> {
  const tail: string[] = [];
  let tailClipped = false;
  let end = output.length;
  while (end > 0 && tail.length < 5) {
    const start = output.lastIndexOf("\n", end - 1) + 1;
    const line = output.slice(start, end).replace(/\r$/, "").split("\r").at(-1)!.trimEnd();
    end = start - 1;
    if (!line.trim()) continue;
    const bytes = encoder.encode(line.slice(0, 513));
    if (bytes.length > 512) {
      tailClipped = true;
      let cut = 512;
      while ((bytes[cut] & 0xc0) === 0x80) cut--;
      tail.unshift(decoder.decode(bytes.subarray(0, cut)) + "…");
    } else {
      tail.unshift(line);
    }
  }
  let tailOmitted = 0;
  for (let i = 0; i <= end; i++) if (output[i] === "\n") tailOmitted++;
  return { tail: tail.length ? tail : undefined, tailOmitted, tailClipped };
}

const commandVerbs: Readonly<Record<string, string>> = {
  read: "Read",
  search: "Search",
  list: "List",
  listFiles: "List",
  inspect: "Inspect",
  stage: "Stage",
  commit: "Commit",
  skill: "Skill",
};

function commandVerb(item: CommandItem, kind?: string): string {
  if (kind && commandVerbs[kind]) return commandVerbs[kind];
  if (item.status === "declined") return "Denied";
  return item.status === "inProgress" ? "Running" : "Ran";
}

function commandSegments(item: CommandItem): string[] {
  return item.display?.segments ?? (item.commandActions ?? []).map((action) => action.command);
}

export function commandResult(item: CommandItem): Value {
  return {
    kind: "op",
    verb: commandVerb(item),
    workdir: item.display?.effectiveCwd || item.cwd || undefined,
    batchExit: commandSegments(item).length > 1,
    running: item.status === "inProgress",
    failed: item.status === "failed" || item.status === "declined",
    exitCode: item.exitCode ?? undefined,
    duration: item.durationMs ?? undefined,
  };
}

function commandStepFields(
  item: CommandItem,
  index: number,
  fallbackCode: string,
  verb: string,
): Pick<Value, "kind" | "code" | "lang" | "label" | "reads" | "search"> {
  const detail = item.display?.stepDetails?.[index];
  if (detail?.type === "search" && detail.query) {
    return {
      search: {
        query: detail.query,
        targets: [...detail.targets],
      },
    };
  }
  if (detail?.type === "reads" && detail.targets.length) {
    const nonFile = isNonFileReadSegment(fallbackCode, verb);
    return {
      kind: "reads",
      reads: detail.targets.map((target) => ({
        path: target.path,
        ...(target.ranges.length ? { ranges: [...target.ranges] } : {}),
        ...(nonFile ? { nonFile: true } : {}),
      })),
    };
  }
  const subject = item.display?.stepSubjects?.[index];
  return {
    code: subject ?? fallbackCode,
    lang: subject ? "text" : "bash",
  };
}

export function commandValues(item: CommandItem): Value[] {
  const segments = commandSegments(item);
  const kinds = item.display?.stepKinds;
  const actions = item.commandActions ?? [];
  if (segments.length < 2) {
    const fallbackCode = item.display?.segments[0] ?? item.display?.script ?? item.command;
    const verb = commandVerb(
      item,
      kinds?.[0] ?? (actions.length === 1 ? actions[0].type : undefined),
    );
    return [
      {
        ...commandResult(item),
        verb,
        ...commandStepFields(item, 0, fallbackCode, verb),
        ...commandTail(item.aggregatedOutput ?? ""),
      },
    ];
  }
  const workdir = item.display?.effectiveCwd || item.cwd || undefined;
  // Source steps describe the script, not which steps ran; the trailing batchExit
  // row holds the invocation outcome, timing, and combined output.
  const steps: Value[] = segments.map((code, i) => {
    const verb = commandVerb(item, kinds?.[i] ?? (!item.display ? actions[i]?.type : undefined));
    return {
      kind: "op",
      verb,
      ...commandStepFields(item, i, code, verb),
      workdir,
    };
  });
  steps.push({
    ...commandResult(item),
    ...commandTail(item.aggregatedOutput ?? ""),
  });
  return steps;
}
