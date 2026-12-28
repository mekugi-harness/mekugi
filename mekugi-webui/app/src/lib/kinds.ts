import type { Entry, Value } from "./protocol";

// Tool verbs fall into three families that carry the transcript's colour:
// commands that run, reads that inspect, and writes that change the workspace.
type Family = "run" | "read" | "write" | "fail";

const families: Record<string, Family> = {
  run: "run",
  ran: "run",
  running: "run",
  check: "run",
  "run javascript": "run",
  call: "run",
  custom: "run",
  mcp: "run",
  read: "read",
  view: "read",
  project: "read",
  search: "read",
  list: "read",
  status: "read",
  inspect: "read",
  diff: "read",
  skill: "read",
  attached: "read",
  attach: "read",
  "attached skill": "read",
  edit: "write",
  edited: "write",
  create: "write",
  created: "write",
  delete: "write",
  deleted: "write",
  move: "write",
  moved: "write",
  copy: "write",
  copied: "write",
  commit: "write",
  committed: "write",
  stage: "write",
  conflict: "write",
  error: "fail",
  "attach failed": "fail",
};

export function family(verb: string | undefined): Family | undefined {
  return verb ? families[verb.toLowerCase()] : undefined;
}

// A label that begins with its separator, as "· via `python3`", annotates the
// value's code, which is the subject.
export function annotates(value: Value): boolean {
  return !!value.code && !!value.label?.startsWith("· ");
}

export function failed(value: Value): boolean {
  return (
    !!value.failed ||
    (value.exitCode ?? 0) !== 0 ||
    !!value.hook?.hasError ||
    value.hook?.status === "failed"
  );
}

export function isUser(entry: Entry): boolean {
  return !!entry.turn;
}

// A summary's bold lead is its title. Untitled summaries use a prose first
// line instead, so a one-line thought reads as its own row.
export function reasoningTitle(body: string): string | undefined {
  const bold = body.match(/^\*\*([^\n*]+)\*\*/)?.[1]?.trim();
  if (bold) return bold;
  const first = body.split("\n", 1)[0].trim();
  return first && !/^(?:[-*+>#|]|\d+[.)]\s|```|~~~)/.test(first) ? first : undefined;
}

export function reasoningBody(body = "", title?: string): string {
  if (!title) return body.trim();
  for (const lead of [`**${title}**`, title]) {
    if (body.startsWith(lead)) return body.slice(lead.length).trim();
  }
  return body.trim();
}

export function hasDetails(entry: Entry, owner = "/root", labelClipped = false): boolean {
  return (
    labelClipped ||
    !!entry.values?.some(
      (value) =>
        value.detailsAvailable &&
        (!value.detailsAvailable.owner || value.detailsAvailable.owner === owner),
    )
  );
}

const editVerbs = new Set([
  "edit",
  "edited",
  "create",
  "created",
  "delete",
  "deleted",
  "move",
  "moved",
  "copy",
  "copied",
]);

// An entry whose values are file-edit operations opens
// the Changes pane instead of raw Activity details when saved changes exist.
export function isEditEntry(entry: Entry): boolean {
  const values = entry.values;
  if (!values?.length) return false;
  if (entry.outcome === "error" || values.some(failed)) return false;
  return values.every((value) => editVerbs.has((value.verb ?? "").toLowerCase()));
}

export function editEntryPaths(entry: Entry): string[] {
  const out: string[] = [];
  const push = (path?: string) => {
    if (path && !out.includes(path)) out.push(path);
  };
  for (const value of entry.values ?? []) {
    push(value.path);
    for (const change of value.changes ?? []) push(change.path);
    if (!value.path && !value.changes?.length && value.label) {
      const match = value.label.match(/^`([^`]+)`/);
      push(match?.[1]);
    }
  }
  return out;
}

const editCounts = /^(?:(?:\+(\d+) −(\d+)(?: · ×(\d+))?)|×(\d+))$/;

function parseEditLabel(
  label?: string,
): { added: number; removed: number; count: number } | undefined {
  if (label === undefined) return { added: 0, removed: 0, count: 1 };
  const match = label.match(editCounts);
  if (!match) return undefined;
  return {
    added: match[1] ? Number(match[1]) : 0,
    removed: match[2] ? Number(match[2]) : 0,
    count: match[3] ? Number(match[3]) : match[4] ? Number(match[4]) : 1,
  };
}

// A settled one-file edit or creation, as one fileChange item records it.
function settledEdit(entry: Entry): Value | undefined {
  const value = entry.values?.length === 1 ? entry.values[0] : undefined;
  if (
    entry.kind !== "tool" ||
    entry.running ||
    entry.outcome === "error" ||
    value?.kind !== "op" ||
    !value.path ||
    value.effect ||
    value.running ||
    value.pending ||
    value.skipped ||
    failed(value) ||
    !parseEditLabel(value.label)
  )
    return undefined;
  return value;
}

// Consecutive settled edits to one file share a row, as successive code-mode
// writes do. A created file stays created; moves, deletions and
// unsettled or failed edits stay separate.
export function joinsEdit(first: Entry, next: Entry): boolean {
  const a = settledEdit(first);
  const b = settledEdit(next);
  return (
    !!a &&
    !!b &&
    (a.verb === "Edit" || a.verb === "Create") &&
    b.verb === "Edit" &&
    a.path === b.path &&
    first.agent === next.agent &&
    !!first.retainedFileChange === !!next.retainedFileChange &&
    a.workdir === b.workdir &&
    (a.sources ?? []).join() === (b.sources ?? []).join()
  );
}

// One row for a file's consecutive edits: counts add up, the diffs stay in
// order, and "×N" names the edits it stands for.
export function mergeEdits(entries: readonly Entry[]): Entry {
  const [first] = entries;
  const value = first.values?.[0];
  if (entries.length < 2 || !value) return first;
  let added = 0;
  let removed = 0;
  let count = 0;
  for (const entry of entries) {
    const parsed = parseEditLabel(entry.values?.[0]?.label);
    if (parsed) {
      added += parsed.added;
      removed += parsed.removed;
      count += parsed.count;
    } else {
      count += 1;
    }
  }
  const counts = added || removed ? `+${added} −${removed} · ` : "";
  const diffs = entries.flatMap((entry) => entry.values?.[0]?.code ?? []);
  const editItemIds = first.retainedFileChange
    ? entries.flatMap((entry) => {
        const id = entry.content?.itemId ?? entry.itemId;
        return id ? [id] : [];
      })
    : undefined;
  return {
    ...first,
    ...(editItemIds?.length ? { editItemIds } : {}),
    values: [
      {
        ...value,
        label: `${counts}×${count}`,
        code: diffs.join("\n") || undefined,
      },
    ],
  };
}

// An image artifact has a bound source, never inferred from a path label.
export function isView(entry: Entry): boolean {
  return (
    entry.kind === "tool" &&
    !!entry.images?.length &&
    entry.values?.length === 1 &&
    ["view", "generated"].includes((entry.values[0].verb ?? "").toLowerCase())
  );
}

// Delivered replies retain their complete authored body alongside summary/details.
export function responseText(kind?: string, text = "", body = ""): string {
  const response =
    kind === "reply"
      ? body
      : kind === "text" || kind === "final" || kind === "assistant"
        ? text
        : "";
  return response.trim() ? response : "";
}
