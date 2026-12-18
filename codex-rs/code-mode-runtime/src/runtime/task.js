(() => {
  const invoke = globalThis.task;

  function ensureObject(value, name) {
    if (value === null || typeof value !== "object" || Array.isArray(value)) {
      throw new TypeError(`${name} must be an object`);
    }
    return value;
  }

  globalThis.task = Object.freeze({
    async get() {
      if (arguments.length > 0) {
        throw new TypeError("task.get() takes no arguments");
      }
      return await invoke({ op: "get" });
    },
    async start(input) {
      ensureObject(input, "input");
      return await invoke({ op: "start", input });
    },
    async update(input) {
      ensureObject(input, "input");
      return await invoke({ op: "update", input });
    },
    async complete(input) {
      if (input === undefined) {
        return await invoke({ op: "complete" });
      }
      ensureObject(input, "input");
      return await invoke({ op: "complete", input });
    },
  });
})();
