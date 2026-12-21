import { basename } from "./format";
import type { Listed } from "./protocol";

export type WorktreeEntry = {
  path: string;
  label: string;
  count: number;
};

export type WorkspaceGroup = {
  path: string;
  count: number;
  worktrees: WorktreeEntry[];
};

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

const worktreePathPattern = /^(.+?)\/(?:\.worktrees|\.(?:claude|codex|git)\/worktrees)\/(.+)$/;

function normalizeWorkspacePath(path: string): string {
  const trimmed = path.replace(/\/+$/, "");
  return trimmed || "/";
}

export function parseWorktree(path: string): { parent: string; name: string } | undefined {
  const normalized = normalizeWorkspacePath(path);
  const match = worktreePathPattern.exec(normalized);
  if (!match) return undefined;
  const parent = normalizeWorkspacePath(match[1]);
  const name = match[2];
  if (!parent || !name) return undefined;
  return { parent, name };
}

export function workspaceGroups(threads: Iterable<Pick<Listed, "workspace">>): WorkspaceGroup[] {
  const groups = new Map<string, WorkspaceGroup>();
  const children = new Map<string, Map<string, WorktreeEntry>>();
  for (const { workspace } of threads) {
    if (!workspace) continue;
    const parsed = parseWorktree(workspace);
    const root = parsed ? parsed.parent : normalizeWorkspacePath(workspace);
    let group = groups.get(root);
    if (!group) {
      group = { path: root, count: 0, worktrees: [] };
      groups.set(root, group);
    }
    group.count++;
    if (parsed) {
      let groupChildren = children.get(root);
      if (!groupChildren) {
        groupChildren = new Map();
        children.set(root, groupChildren);
      }
      const key = normalizeWorkspacePath(workspace);
      let entry = groupChildren.get(key);
      if (!entry) {
        entry = { path: workspace, label: parsed.name, count: 0 };
        groupChildren.set(key, entry);
        group.worktrees.push(entry);
      }
      entry.count++;
    }
  }
  return [...groups.values()];
}

export function matchesWorkspace(
  threadWorkspace: string | undefined,
  selectedWorkspace: string,
): boolean {
  if (!threadWorkspace) return false;
  const normalizedThread = normalizeWorkspacePath(threadWorkspace);
  const normalizedSelected = normalizeWorkspacePath(selectedWorkspace);
  if (normalizedThread === normalizedSelected) return true;
  return parseWorktree(normalizedThread)?.parent === normalizedSelected;
}

export function updateAge(updated: number, now: number) {
  const minutes = Math.floor((now - updated) / 60_000);
  if (minutes < 1) return "now";
  if (minutes < 60) return `${minutes}m`;
  if (minutes < 1440) return `${Math.floor(minutes / 60)}h`;
  return `${Math.floor(minutes / 1440)}d`;
}
