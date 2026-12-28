import type { ThreadChangeFileDiff, ThreadItem, Value } from "./protocol";
import { workspacePath } from "./diff";

export type Receipt = {
  key: string;
  sequence: number;
  value: Value;
  transition?: string;
  start: number;
  end: number;
  command?: string;
  shown?: Value;
};

export function editReceipt(
  key: string,
  item: ThreadItem,
  sequence: number,
  file: ThreadChangeFileDiff,
  workspace: string,
): Receipt {
  const path = workspacePath(file.absolutePath ?? file.path, workspace);
  const shell = item.type === "commandExecution";
  const value: Value = {
    kind: "op",
    verb:
      file.status === "A"
        ? "Create"
        : file.status === "D"
          ? "Delete"
          : file.status === "R"
            ? "Move"
            : "Edit",
    path: file.movedFrom ? `${workspacePath(file.movedFrom, workspace)} => ${path}` : path,
    effect: shell || undefined,
    capture: shell ? { itemId: item.id, path: file.absolutePath } : undefined,
    label:
      file.additions >= 0 && file.deletions >= 0
        ? `+${file.additions} −${file.deletions}`
        : undefined,
  };
  const start = item.startedAtMs;
  const end = item.completedAtMs;
  const state = file.catalogState;
  // Old servers and incomplete captures do not establish equivalence.
  const transition =
    state &&
    state.before !== state.after &&
    file.absolutePath &&
    start != null &&
    end != null &&
    end >= start
      ? JSON.stringify([file.absolutePath, file.movedFrom, state.before, state.after])
      : undefined;
  return {
    key,
    sequence,
    value,
    transition,
    start: start ?? 0,
    end: end ?? 0,
    command: shell ? item.command : undefined,
    shown: value,
  };
}

// Group only runs sharing a common instant, not transitive overlap chains.
// An explicit operation is never hidden, even if two writes look identical.
function reconcile(rows: Set<Receipt>) {
  const edits: Receipt[] = [];
  const shells: Receipt[] = [];
  for (const row of rows) {
    row.shown = row.value;
    (row.value.effect ? shells : edits).push(row);
  }
  shells.sort((a, b) => a.start - b.start || a.sequence - b.sequence);
  let owner: Receipt | undefined;
  let until = 0;
  let observers: string[] = [];
  for (const shell of shells) {
    // A filesystem journal can publish the write after the shell exits.
    // Its completion timestamp is publication time, not mutation time.
    if (edits.some((edit) => shell.start <= edit.start && edit.start <= shell.end)) {
      shell.shown = undefined;
    } else if (!owner || shell.start >= until) {
      owner = shell;
      until = shell.end;
      observers = [];
    } else {
      shell.shown = undefined;
      until = Math.min(until, shell.end);
      observers.push(shell.command!);
      owner.shown = { ...owner.value, observers };
    }
  }
}

// Captures arrive across independent live completions and history pages.
// Reproject only the items sharing a changed transition.
export class EditReceipts {
  readonly items = new Map<string, Receipt[]>();
  readonly #transitions = new Map<string, Set<Receipt>>();

  update(
    key: string,
    rows: Receipt[],
    publish: (key: string, values: Value[]) => void,
    previousPage?: Receipt[],
  ) {
    const changed = new Set<string>();
    for (const old of previousPage ? [] : (this.items.get(key) ?? [])) {
      if (!old.transition) continue;
      this.#transitions.get(old.transition)?.delete(old);
      changed.add(old.transition);
    }
    const snapshot = previousPage ? previousPage.concat(rows) : rows;
    snapshot.sort((a, b) => a.sequence - b.sequence);
    this.items.set(key, snapshot);
    for (const row of rows) {
      if (!row.transition) continue;
      let group = this.#transitions.get(row.transition);
      if (!group) this.#transitions.set(row.transition, (group = new Set()));
      group.add(row);
      changed.add(row.transition);
    }
    const affected = new Set([key]);
    for (const transition of changed) {
      const group = this.#transitions.get(transition)!;
      if (!group.size) this.#transitions.delete(transition);
      reconcile(group);
      for (const row of group) affected.add(row.key);
    }
    for (const target of affected) {
      publish(
        target,
        this.items.get(target)!.flatMap((row) => row.shown ?? []),
      );
    }
    return snapshot;
  }
}
