import { describe, expect, test } from "bun:test";
import { UndoManager, threadUndoKey } from "./undo.svelte";

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

describe("UndoManager", () => {
  test("cancelling within the undo window is a no-op and unhides the target", async () => {
    const manager = new UndoManager();
    const key = threadUndoKey("studio", "t-1");
    let committed = 0;
    let undone = 0;

    const id = manager.schedule({
      targetKey: key,
      label: "Thread deleted",
      title: "Release notes",
      machine: "Studio",
      icon: "delete",
      durationMs: 40,
      commit: async () => {
        committed += 1;
        return undefined;
      },
      onundo: () => {
        undone += 1;
      },
    });

    expect(manager.isHidden(key)).toBe(true);
    expect(manager.items).toHaveLength(1);
    expect(committed).toBe(0);

    expect(manager.cancel(id)).toBe(true);
    expect(manager.isHidden(key)).toBe(false);
    expect(manager.items).toHaveLength(0);
    expect(undone).toBe(1);

    await sleep(60);
    expect(committed).toBe(0);
  });

  test("commits after the undo window expires and clears hidden state", async () => {
    const manager = new UndoManager();
    const key = threadUndoKey("studio", "t-2");
    let committed = 0;

    manager.schedule({
      targetKey: key,
      label: "Thread archived",
      title: "Build pipeline",
      machine: "Studio",
      icon: "archive",
      durationMs: 30,
      commit: async () => {
        committed += 1;
        return undefined;
      },
    });

    expect(manager.isHidden(key)).toBe(true);
    await sleep(55);
    expect(committed).toBe(1);
    expect(manager.isHidden(key)).toBe(false);
    expect(manager.items).toHaveLength(0);
    expect(manager.error).toBeUndefined();
  });

  test("pause holds the timer and resume commits after the remaining window", async () => {
    const manager = new UndoManager();
    const key = threadUndoKey("studio", "t-3");
    let committed = 0;

    const id = manager.schedule({
      targetKey: key,
      label: "Thread archived",
      icon: "archive",
      durationMs: 40,
      commit: async () => {
        committed += 1;
        return undefined;
      },
    });

    await sleep(10);
    manager.pause(id);
    await sleep(50);
    expect(committed).toBe(0);
    expect(manager.items).toHaveLength(1);

    manager.resume(id);
    await sleep(55);
    expect(committed).toBe(1);
    expect(manager.items).toHaveLength(0);
  });

  test("surfaces error and restores visibility when delayed commit fails", async () => {
    const manager = new UndoManager();
    const key = threadUndoKey("studio", "t-4");

    manager.schedule({
      targetKey: key,
      label: "Thread deleted",
      icon: "delete",
      durationMs: 20,
      commit: async () => "Could not delete thread.",
    });

    await sleep(45);
    expect(manager.isHidden(key)).toBe(false);
    expect(manager.error).toBe("Could not delete thread.");
    manager.clearError();
    expect(manager.error).toBeUndefined();
  });

  test("deduplicates pending entries for the same targetKey", () => {
    const manager = new UndoManager();
    const key = threadUndoKey("studio", "t-5");

    const first = manager.schedule({
      targetKey: key,
      label: "Thread archived",
      icon: "archive",
      durationMs: 500,
      commit: async () => undefined,
    });
    const second = manager.schedule({
      targetKey: key,
      label: "Thread archived",
      icon: "archive",
      durationMs: 500,
      commit: async () => undefined,
    });

    expect(second).toBe(first);
    expect(manager.items).toHaveLength(1);
    manager.reset();
  });
});
