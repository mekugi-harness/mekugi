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

export function stateBox<T>(initial: T): { value: T } {
  let value = $state.raw(initial);
  return {
    get value() {
      return value;
    },
    set value(next: T) {
      value = next;
    },
  };
}

export async function mountEffectRoot<T>(fn: () => T): Promise<{
  value: T;
  flush: () => Promise<void>;
  dispose: () => void;
}> {
  let value!: T;
  const dispose = $effect.root(() => {
    value = fn();
  });
  await flushMicrotasks();
  return { value, flush: flushMicrotasks, dispose };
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
