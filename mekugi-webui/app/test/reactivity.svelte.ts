async function flushMicrotasks(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
}

export async function observeEffects(callbacks: readonly (() => void)[]): Promise<{
  flush: () => Promise<void>;
  dispose: () => void;
}> {
  const dispose = $effect.root(() => {
    for (const callback of callbacks) {
      $effect.pre(callback);
    }
  });
  await flushMicrotasks();
  return { flush: flushMicrotasks, dispose };
}

export function trackDerived<T>(fn: () => T): {
  read: () => T;
  readonly runs: number;
  dispose: () => void;
} {
  let runs = 0;
  let read!: () => T;
  const dispose = $effect.root(() => {
    const value = $derived.by(() => {
      runs++;
      return fn();
    });
    read = () => value;
  });
  return {
    read,
    get runs() {
      return runs;
    },
    dispose,
  };
}
