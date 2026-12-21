import { duration } from "./format";
import { failed, isEditEntry } from "./kinds";
import type { ToolMode } from "./preferences.svelte";
import type { Entry } from "./protocol";

const inspections = new Map([
  ["Read", "read"],
  ["Search", "search"],
  ["List", "list"],
  ["Inspect", "inspection"],
  ["Skill", "skill"],
  ["search", "search"],
]);

// A batch's final Ran value describes the whole script. Count source steps
// separately without inferring an exit status for any individual step.
function activity(entry: Entry, mode: ToolMode) {
  const values = entry.values;
  if (
    entry.running ||
    entry.outcome ||
    entry.sourceReceipts?.length ||
    !values?.length ||
    values.some(
      (v) =>
        failed(v) || v.approval || v.running || v.live || v.pending || v.skipped || v.questions,
    )
  )
    return;

  const result = values.find((v) => v.batchExit) ?? values[0];
  const workdir = result.workdir;
  const fileChange = isEditEntry(entry);
  const edits = fileChange || values.some((v) => v.effect || v.changes);
  const media = entry.images?.length || entry.audio?.length;
  const standalone = ["Call", "Checked", "search", "View", "Generated"].includes(result.verb ?? "");
  if (!standalone && !fileChange && result.exitCode !== 0) return;
  if (result.batchExit && result.verb !== "Ran") return;
  if (values.some((v) => !v.effect && v.workdir !== workdir)) return;

  if (mode === "compact") {
    return { workdir, labels: [edits ? "edit" : media ? "media result" : "tool call"] };
  }
  if (edits || media) return;
  const labels: string[] = [];
  for (const value of values) {
    if (value.batchExit) continue;
    const label = inspections.get(value.verb ?? "");
    if (!label) return;
    labels.push(label + " step");
  }
  if (labels.length) return { workdir, labels };
}

type Row = { entry: Entry; id: string };
type Group<T> = { members: T[]; counts: Map<string, number>; workdir?: string };

export function groupTools<T extends Row>(
  rows: readonly T[],
  dirs: string[],
  mode: ToolMode,
  current: (entry: Entry) => Entry,
  focused?: string,
): { grouped: readonly (T & { activity?: Group<T> })[]; directories: string[] } {
  const grouped: (T & { activity?: Group<T> })[] = [];
  if (mode === "expanded") return { grouped: rows, directories: dirs };
  const directories: string[] = [];
  for (const [index, row] of rows.entries()) {
    const entry = row.entry;
    const tool =
      entry.kind === "tool" && row.id !== focused ? activity(current(entry), mode) : undefined;
    const last = grouped.at(-1);
    let group: Group<T> | undefined;
    if (
      tool &&
      last?.activity &&
      entry.turnId &&
      entry.turnId === last.entry.turnId &&
      entry.agent === last.entry.agent &&
      tool.workdir === last.activity.workdir &&
      dirs[index] === directories.at(-1)
    ) {
      group = last.activity;
    } else {
      if (tool) group = { members: [], counts: new Map(), workdir: tool.workdir };
      grouped.push(group ? { ...row, activity: group } : row);
      directories.push(dirs[index]);
    }
    if (tool && group) {
      group.members.push(row);
      for (const label of tool.labels) group.counts.set(label, (group.counts.get(label) ?? 0) + 1);
    }
  }
  return { grouped, directories };
}

export function activitySummary(group: Group<Row>) {
  const parts = Array.from(group.counts, ([label, n]) => n + " " + label + (n === 1 ? "" : "s"));
  const ms = group.members.length === 1 && group.members[0].entry.values?.at(-1)?.duration;
  if (ms) parts.push(duration(ms));
  return parts.join(" · ");
}
