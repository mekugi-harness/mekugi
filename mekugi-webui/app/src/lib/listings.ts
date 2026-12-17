import { basename } from "./format";
import type { Listed } from "./protocol";

export function threadName(thread: Listed): string {
  return thread.title || (thread.workspace && basename(thread.workspace)) || thread.id;
}

export function activity(thread: Listed) {
  if (thread.waiting || thread.status.alert) return "attention";
  return thread.status.running ? "working" : "idle";
}

export function activityCounts(threads: Listed[]) {
  const counts = { working: 0, attention: 0, idle: 0 };
  for (const thread of threads) counts[activity(thread)]++;
  return counts;
}

// Preserve enough of a path to distinguish projects that share a basename.
export function projectLabels(workspaces: Iterable<string>) {
  const labels = new Map<string, string>();
  const first = new Map<string, string>();
  for (const path of workspaces) {
    const name = basename(path) || path;
    const other = first.get(name);
    if (other && other !== path) {
      labels.set(other, other);
      labels.set(path, path);
    } else {
      first.set(name, path);
      labels.set(path, name);
    }
  }
  return labels;
}

export function updateAge(updated: number, now: number) {
  const minutes = Math.floor((now - updated) / 60_000);
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m`;
  if (minutes < 1440) return `${Math.floor(minutes / 60)}h`;
  return `${Math.floor(minutes / 1440)}d`;
}
