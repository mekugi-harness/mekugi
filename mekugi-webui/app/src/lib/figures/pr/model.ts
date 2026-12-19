import { parseSources, type Source } from "../shared/model";
import { glyphs, parse as parseStatus, type Model as Status } from "../status/model";

type Changes = { files: number; additions: number; deletions: number; commits?: number };
export type Model = {
  family: "pr";
  state: string;
  primary: Source;
  author?: string;
  head?: string;
  base?: string;
  commit?: string;
  observed?: string;
  changes?: Changes;
  review?: string;
  unresolved?: number;
  checks: Status | "Checks unknown" | "No checks reported";
  links: Source[];
};

function count(n: unknown): n is number {
  return typeof n === "number" && Number.isSafeInteger(n) && n >= 0;
}
function changesValid(value: unknown): value is Changes {
  if (!value || typeof value !== "object") return false;
  const c = value as Record<string, unknown>;
  return (
    count(c.files) &&
    count(c.additions) &&
    count(c.deletions) &&
    (c.commits === undefined || count(c.commits))
  );
}
function optional(value: unknown, max: number): value is string | undefined {
  return (
    value === undefined || (typeof value === "string" && !!value.trim() && [...value].length <= max)
  );
}
function checksModel(items: unknown, counts: unknown): Model["checks"] | null {
  if (items === undefined && counts === undefined) return "Checks unknown";
  if (
    !Array.isArray(items) ||
    !counts ||
    typeof counts !== "object" ||
    Object.keys(counts).length !== 9
  )
    return null;
  const totals = counts as Record<string, unknown>;
  const states = Object.keys(glyphs);
  if (!items.length)
    return totals.total === 0 && states.every((key) => totals[key] === 0)
      ? "No checks reported"
      : null;
  return parseStatus({
    type: "status",
    layout: "summary",
    items,
    counts,
    aggregate: states.find((key) => totals[key]),
  });
}

export function parse(data: Record<string, unknown>): Model | null {
  const {
    repo,
    number,
    url,
    state,
    author,
    head,
    base,
    commit,
    observedAt,
    changes,
    review,
    unresolved,
  } = data;
  const links = parseSources(data.links);
  const checks = checksModel(data.checks, data.checkCounts);
  if (
    typeof data.title !== "string" ||
    !data.title.trim() ||
    typeof repo !== "string" ||
    [...repo].length > 200 ||
    !/^[^/\\?#\s]+\/[^/\\?#\s]+$/u.test(repo) ||
    !count(number) ||
    number === 0 ||
    typeof url !== "string" ||
    !parseSources([{ label: "PR", url }]) ||
    typeof state !== "string" ||
    !["draft", "open", "merged", "closed"].includes(state) ||
    !optional(author, 100) ||
    !optional(head, 255) ||
    !optional(base, 255) ||
    (commit !== undefined && (typeof commit !== "string" || !/^[0-9a-f]{7,64}$/.test(commit))) ||
    (observedAt !== undefined && !count(observedAt)) ||
    (changes !== undefined && !changesValid(changes)) ||
    (review !== undefined &&
      (typeof review !== "string" ||
        !["approved", "changes_requested", "required", "pending", "unknown"].includes(review))) ||
    (unresolved !== undefined && !count(unresolved)) ||
    !links ||
    links.length > 4 ||
    !checks
  )
    return null;
  let observed;
  if (observedAt !== undefined) {
    const date = new Date(observedAt * 1000);
    observed = Number.isFinite(date.getTime())
      ? date.toISOString().replace("T", " ").replace(".000Z", " UTC")
      : String(observedAt) + " Unix seconds";
  }
  return {
    family: "pr",
    primary: { label: repo + " #" + number, url },
    state,
    author,
    head,
    base,
    commit,
    observed,
    changes,
    review,
    unresolved,
    links,
    checks,
  };
}
