import { SvelteSet } from "svelte/reactivity";

export const UNDO_WINDOW_MS = 5000;

export type UndoIcon = "archive" | "delete" | "close";

export type UndoItem = {
  id: string;
  targetKey: string;
  label: string;
  title?: string;
  machine?: string;
  icon: UndoIcon;
  durationMs: number;
};

export type ScheduleUndoOptions = {
  targetKey: string;
  label: string;
  title?: string;
  machine?: string;
  icon: UndoIcon;
  durationMs?: number;
  commit: () => Promise<string | undefined>;
  onundo?: () => void;
};

export function threadUndoKey(machineId: string, stateId: string): string {
  return `thread:${machineId}:${stateId}`;
}

type PendingEntry = {
  item: UndoItem;
  commit: () => Promise<string | undefined>;
  onundo?: () => void;
  remainingMs: number;
  runningSince?: number;
  timer?: ReturnType<typeof setTimeout>;
  paused: boolean;
  committing: boolean;
};

let nextId = 0;

export class UndoManager {
  items = $state<UndoItem[]>([]);
  error = $state<string>();
  #hiddenKeys = new SvelteSet<string>();
  #entries = new Map<string, PendingEntry>();

  isHidden(targetKey: string): boolean {
    return this.#hiddenKeys.has(targetKey);
  }

  clearError(): void {
    this.error = undefined;
  }

  schedule(options: ScheduleUndoOptions): string {
    const existing = this.#entries.get(options.targetKey);
    if (existing) return existing.item.id;

    const durationMs = options.durationMs ?? UNDO_WINDOW_MS;
    const item: UndoItem = {
      id: `undo-${++nextId}`,
      targetKey: options.targetKey,
      label: options.label,
      title: options.title,
      machine: options.machine,
      icon: options.icon,
      durationMs,
    };
    const entry: PendingEntry = {
      item,
      commit: options.commit,
      onundo: options.onundo,
      remainingMs: durationMs,
      paused: false,
      committing: false,
    };

    this.#entries.set(options.targetKey, entry);
    this.#hiddenKeys.add(options.targetKey);
    this.error = undefined;
    this.items = [...this.items, item];
    this.#startTimer(entry);
    return item.id;
  }

  pause(id: string): void {
    const entry = this.#find(id);
    if (!entry || entry.paused || entry.committing) return;
    clearTimeout(entry.timer);
    entry.timer = undefined;
    if (entry.runningSince !== undefined) {
      entry.remainingMs = Math.max(0, entry.remainingMs - (Date.now() - entry.runningSince));
      entry.runningSince = undefined;
    }
    entry.paused = true;
  }

  resume(id: string): void {
    const entry = this.#find(id);
    if (!entry || !entry.paused || entry.committing) return;
    entry.paused = false;
    if (entry.remainingMs <= 0) {
      void this.#commit(entry);
      return;
    }
    this.#startTimer(entry);
  }

  cancel(id: string): boolean {
    const entry = this.#find(id);
    if (!entry || entry.committing) return false;
    clearTimeout(entry.timer);
    this.#entries.delete(entry.item.targetKey);
    this.#hiddenKeys.delete(entry.item.targetKey);
    this.items = this.items.filter((item) => item.id !== id);
    entry.onundo?.();
    return true;
  }

  reset(): void {
    for (const entry of this.#entries.values()) clearTimeout(entry.timer);
    this.#entries.clear();
    this.#hiddenKeys.clear();
    this.items = [];
    this.error = undefined;
  }

  #find(id: string): PendingEntry | undefined {
    for (const entry of this.#entries.values()) {
      if (entry.item.id === id) return entry;
    }
    return undefined;
  }

  #startTimer(entry: PendingEntry): void {
    clearTimeout(entry.timer);
    entry.runningSince = Date.now();
    entry.timer = setTimeout(() => {
      void this.#commit(entry);
    }, entry.remainingMs);
  }

  async #commit(entry: PendingEntry): Promise<void> {
    if (entry.committing || this.#entries.get(entry.item.targetKey) !== entry) return;
    entry.committing = true;
    clearTimeout(entry.timer);
    entry.timer = undefined;
    this.items = this.items.filter((item) => item.id !== entry.item.id);
    const failure = await entry.commit();
    if (this.#entries.get(entry.item.targetKey) === entry) {
      this.#entries.delete(entry.item.targetKey);
      this.#hiddenKeys.delete(entry.item.targetKey);
    }
    if (failure) this.error = failure;
  }
}

export const undo = new UndoManager();
