import type { LineRange } from "./detail-link";
import type { ThreadItem, Value } from "./protocol";

type CommandItem = Extract<ThreadItem, { type: "commandExecution" }>;

export const commandFileLookup = Symbol("command file lookup");
export type CommandFileLookup = () =>
  | {
      has(path: string): boolean;
      check(paths: string[]): void;
      watch(path: string): () => void;
    }
  | undefined;
const unsupportedPathControls = ["\0", "\r", "\n", "\x1b"];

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
  if (target === "~" || target.startsWith("~/")) {
    const rest = target === "~" ? "" : normalizePosix(target.slice(2));
    if (!rest || rest === ".") return "~";
    return rest === ".." || rest.startsWith("../") ? target : `~/${rest}`;
  }
  const rawWorkdir = workdir ?? "";
  const rawWorkspace = workspace ?? "";
  let base = "";
  if (rawWorkdir) {
    base =
      !rawWorkdir.startsWith("/") && rawWorkspace ? `${rawWorkspace}/${rawWorkdir}` : rawWorkdir;
  } else if (rawWorkspace) {
    base = rawWorkspace;
  }
  return base ? normalizePosix(`${base}/${target}`) : normalizePosix(target);
}

export function commandFileCandidate(
  target: string,
  value: Pick<Value, "verb" | "workdir">,
  workspace?: string,
  nonFile?: boolean,
): string {
  if (
    nonFile ||
    value.verb === "Skill" ||
    !target ||
    unsupportedPathControls.some((character) => target.includes(character)) ||
    target === "-" ||
    target === "." ||
    target === ".." ||
    target.endsWith("/") ||
    target.endsWith("/.") ||
    target.endsWith("/..")
  ) {
    return "";
  }
  return resolveCommandPath(target, value.workdir, workspace);
}

function isNonFileReadSegment(segment: string, verb: string): boolean {
  if (verb === "Skill") return true;
  if (verb === "Inspect" && /(?:^|\s)command\s+-v\b/.test(segment)) return true;
  if (verb === "Read" && /(?:^|\s)(?:\S+\/)?msymbol\b/.test(segment)) return true;
  return false;
}

// Inline previews retain the last five nonblank lines, up to 512 UTF-8 bytes
// each. Details reads the complete aggregate, including lines clipped here.
const encoder = new TextEncoder();
const decoder = new TextDecoder();
export function commandTail(output: string): Pick<Value, "tail" | "tailOmitted" | "tailClipped"> {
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
  if (item.status === "declined") return "Run";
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
  const inProgress = item.status === "inProgress";
  // Source steps describe the script, not which steps ran; the trailing batchExit
  // row holds the invocation outcome, timing, and combined output. While the
  // batch is in progress, individual steps are unconfirmed and render dimmed as
  // pending rather than completed.
  const steps: Value[] = segments.map((code, i) => {
    const kind = kinds?.[i] ?? (!item.display ? actions[i]?.type : undefined);
    const verb = inProgress
      ? kind && commandVerbs[kind]
        ? commandVerbs[kind]
        : "Run"
      : commandVerb(item, kind);
    return {
      kind: "op",
      verb,
      ...commandStepFields(item, i, code, verb),
      workdir,
      ...(inProgress ? { pending: true } : {}),
    };
  });
  steps.push({
    ...commandResult(item),
    ...commandTail(item.aggregatedOutput ?? ""),
  });
  return steps;
}
