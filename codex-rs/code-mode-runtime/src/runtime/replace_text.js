(() => {
  const indexOf = String.prototype.indexOf;
  const slice = String.prototype.slice;
  const ownKeys = Object.keys;
  const hasOwn = Object.hasOwn;
  const isArray = Array.isArray;
  const isSafeInteger = Number.isSafeInteger;
  const apply = Reflect.apply;
  const TypeErr = TypeError;
  const RangeErr = RangeError;
  const Err = Error;
  const MAX_ERROR_LINES = 5;

  function invalid(name, expected, code = "ERR_INVALID_ARG_TYPE") {
    const error = code === "ERR_OUT_OF_RANGE"
      ? new RangeErr(`${name} must be ${expected}`)
      : new TypeErr(`${name} must be ${expected}`);
    error.code = code;
    throw error;
  }

  function string(value, name) {
    if (typeof value !== "string") invalid(name, "a string");
    return value;
  }

  function parseExpected(opts) {
    if (opts === undefined) return 1;
    if (opts === null || typeof opts !== "object" || isArray(opts)) {
      invalid("options", "an object");
    }
    const keys = ownKeys(opts);
    for (let i = 0; i < keys.length; i++) {
      if (keys[i] !== "expected") {
        invalid(keys[i], "a supported option", "ERR_INVALID_ARG_VALUE");
      }
    }
    if (!hasOwn(opts, "expected") || opts.expected === undefined) return 1;
    const expected = opts.expected;
    if (typeof expected !== "number") invalid("expected", "a number");
    if (!isSafeInteger(expected) || expected < 1) {
      invalid("expected", "a positive safe integer", "ERR_OUT_OF_RANGE");
    }
    return expected;
  }

  function matchLines(content, offsets, limit) {
    let line = 1;
    let pos = 0;
    let out = "";
    for (let i = 0; i < limit; i++) {
      const target = offsets[i];
      while (pos < target) {
        const nl = apply(indexOf, content, ["\n", pos]);
        if (nl === -1 || nl >= target) break;
        line++;
        pos = nl + 1;
      }
      out += i === 0 ? `${line}` : `, ${line}`;
    }
    return out;
  }

  function replaceText(content, oldText, newText, options) {
    content = string(content, "content");
    oldText = string(oldText, "oldText");
    if (oldText.length === 0) {
      invalid("oldText", "a non-empty string", "ERR_INVALID_ARG_VALUE");
    }
    newText = string(newText, "newText");
    const expected = parseExpected(options);

    const matches = { __proto__: null };
    let stored = 0;
    let count = 0;
    let pos = 0;
    while (true) {
      const idx = apply(indexOf, content, [oldText, pos]);
      if (idx === -1) break;
      if (stored < expected || stored < MAX_ERROR_LINES) {
        matches[stored++] = idx;
      }
      count++;
      pos = idx + oldText.length;
    }

    if (count !== expected) {
      const noun = expected === 1 ? "match" : "matches";
      let message;
      if (count === 0) {
        message = `replaceText: oldText not found (expected ${expected} ${noun})`;
      } else {
        const shown = count < MAX_ERROR_LINES ? count : MAX_ERROR_LINES;
        const lineNoun = shown === 1 ? "line" : "lines";
        const suffix = count > MAX_ERROR_LINES ? ", ..." : "";
        const lines = matchLines(content, matches, shown);
        message = `replaceText: expected ${expected} ${noun}, found ${count} (${lineNoun} ${lines}${suffix})`;
      }
      const error = new Err(message);
      error.code = "ERR_REPLACE_MATCH_COUNT";
      throw error;
    }

    let out = "";
    let cursor = 0;
    for (let i = 0; i < expected; i++) {
      const idx = matches[i];
      out += apply(slice, content, [cursor, idx]) + newText;
      cursor = idx + oldText.length;
    }
    return out + apply(slice, content, [cursor]);
  }

  globalThis.replaceText = replaceText;
})();
