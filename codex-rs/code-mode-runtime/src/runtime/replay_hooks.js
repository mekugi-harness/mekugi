// The prefix planner emits these calls only into disposable source.
function replayHooks(stop, overlay, isProxy, partialReplaceFile) {
  const fs = globalThis.fs;
  const writeFile = fs.writeFile;
  const utils = globalThis.utils;
  const replaceFile = utils.replaceFile;
  const descriptor = Object.getOwnPropertyDescriptor;
  const hasOwn = Object.hasOwn;
  const ownKeys = Reflect.ownKeys;
  const prototype = Object.getPrototypeOf;
  const apply = Reflect.apply;
  const directEval = eval;

  // Capture the fresh realm, not Function#toString, which also says "native"
  // for bound or proxied authored functions. Don't include the cell helpers.
  const seen = new WeakSet([fs, replaceFile, utils.updateJson, as_settled, stream_settled]);
  const builtins = new WeakSet();
  function visit(value) {
    if (value === null || (typeof value !== "object" && typeof value !== "function")) return;
    if (seen.has(value)) return;
    seen.add(value);
    if (typeof value === "function") builtins.add(value);
    for (const key of ownKeys(value)) {
      const property = descriptor(value, key);
      visit(property.value);
      visit(property.get);
      visit(property.set);
    }
    visit(prototype(value));
  }
  visit(globalThis);
  const builtIn = builtins.has.bind(builtins);

  const namespaces = new WeakSet([globalThis]);
  for (const key of ownKeys(globalThis)) {
    const value = descriptor(globalThis, key)?.value;
    if (value !== null && typeof value === "object" && value !== fs) namespaces.add(value);
  }
  const namespace = namespaces.has.bind(namespaces);

  // A builtin can delegate to an authored hook on its inputs (for example,
  // a regexp's symbol method or exec). Inspect descriptors, not getter values.
  function opaque(fn) { return typeof fn === "function" && !builtIn(fn); }
  function safeInput(value) {
    if (value === null || typeof value !== "object") return !opaque(value);
    if (namespace(value)) return true;
    for (let owner = value; owner !== null; owner = prototype(owner)) {
      if (isProxy(owner)) return false;
      const keys = ownKeys(owner);
      for (let i = 0; i < keys.length; i++) {
        const prop = descriptor(owner, keys[i]);
        if (hasOwn(prop, "value") ? opaque(prop.value) : opaque(prop.get) || opaque(prop.set)) {
          return false;
        }
      }
    }
    return true;
  }

  function guarded(receiver, method) {
    return (...args) => {
      // Direct eval cannot be reflected as an ordinary function call. Nor can
      // a native call/apply wrapper authenticate an authored receiver.
      if (!builtIn(method) || method === directEval || !safeInput(receiver)) stop();
      for (let i = 0; i < args.length; i++) {
        if (!safeInput(args[i])) stop();
      }
      try {
        return apply(method, receiver, args);
      } catch {
        // Failure on an unfinished argument isn't a real catch branch.
        stop();
      }
    };
  }
  return {
    stop,
    call(callee) { return guarded(undefined, callee); },
    member(receiver, key) { return guarded(receiver, receiver[key]); },
    replaceFile(receiver, transform) {
      const method = descriptor(utils, "replaceFile");
      if (receiver !== utils || !method || !hasOwn(method, "value") || method.value !== replaceFile) {
        stop();
      }
      return async (path, oldTextOrTransform, newText) => {
        // A provisional literal call must not dispatch an authored callback.
        if (typeof oldTextOrTransform !== (transform ? "function" : "string")) stop();
        try {
          await partialReplaceFile(path, oldTextOrTransform, newText);
        } finally {
          stop();
        }
      };
    },
    write(receiver) {
      const method = descriptor(fs, "writeFile");
      if (receiver !== fs || !method || !hasOwn(method, "value") || method.value !== writeFile) {
        stop();
      }
      return (path, data) => {
        try {
          overlay.fs.writeFile(path, data);
        } finally {
          stop();
        }
      };
    },
  };
}
