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
