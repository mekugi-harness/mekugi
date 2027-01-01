import { basename } from "./format";
import { GEMINI_WEB, type Listed } from "./protocol";

const gemini = { kind: "gemini", label: "Gemini" } as const;
const mekugi = { kind: "mekugi", label: "Mekugi" } as const;
export function nativeBackend(thread: Listed) {
  return thread.modelProvider === GEMINI_WEB ? gemini : mekugi;
}

export function providerKey(row: { thread: Listed; acp?: { agentId: string } }) {
  return row.acp ? "acp:" + row.acp.agentId : nativeBackend(row.thread).kind;
}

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
  return thread.status.running && !thread.status.activeFlags?.includes("waitingOnReminder")
    ? "working"
    : "idle";
}

export function activityCounts(threads: Listed[]) {
  const counts = { working: 0, attention: 0, idle: 0 };
  for (const thread of threads) counts[activity(thread)]++;
  return counts;
}

// Workspace filters are keyed by path. Keep all owners of a shared path together.
export function projectLabels(
  entries: Iterable<{ workspace?: string; machine: string }>,
  mode: "workspace" | "thread",
) {
  const paths = new Map<string, Set<string>>();
  const rawToRoot = new Map<string, string>();
  for (const { workspace, machine } of entries) {
    if (!workspace) continue;
    const root = workspaceRoot(workspace);
    if (mode === "thread") rawToRoot.set(workspace, root);
    const owners = paths.get(root) ?? new Set<string>();
    owners.add(machine);
    paths.set(root, owners);
  }

  const projects = new Map<string, Map<string, string[]>>();
  for (const [path, owners] of paths) {
    const name = basename(path) || path;
    const labels = [...owners];
    labels.sort();
    const owner = labels.join(", ");
    const machines = projects.get(name) ?? new Map<string, string[]>();
    const siblings = machines.get(owner) ?? [];
    siblings.push(path);
    machines.set(owner, siblings);
    projects.set(name, machines);
  }

  const rootLabels = new Map<string, string>();
  for (const [name, machines] of projects) {
    for (const [owner, siblings] of machines) {
      // Thread cards already show their machine on a separate line.
      const suffix = mode === "workspace" && machines.size > 1 ? ` · ${owner}` : "";
      const parents = siblings.map((path) => path.split("/").at(-2));
      const short = suffix && new Set(parents).size === siblings.length;
      siblings.forEach((path, index) => {
        let label = name;
        if (siblings.length > 1) {
          label = short && parents[index] ? `${parents[index]}/${name}` : path;
        }
        rootLabels.set(path, label + suffix);
      });
    }
  }
  if (mode === "workspace") return rootLabels;
  const labels = new Map<string, string>();
  for (const [workspace, root] of rawToRoot) {
    const label = rootLabels.get(root);
    if (label !== undefined) labels.set(workspace, label);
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

export function workspaceRoot(workspace: string) {
  return parseWorktree(workspace)?.parent ?? normalizeWorkspacePath(workspace);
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
