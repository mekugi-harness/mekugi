(() => {
  const reportError =
    typeof globalThis.replaceText === "function" ? globalThis.replaceText : null;
  const indexOf = String.prototype.indexOf;
  const slice = String.prototype.slice;
  const charCodeAt = String.prototype.charCodeAt;
  const stringify = JSON.stringify;
  const ownKeys = Object.keys;
  const hasOwn = Object.hasOwn;
  const isArray = Array.isArray;
  const isSafeInteger = Number.isSafeInteger;
  const apply = Reflect.apply;
  const TypeErr = TypeError;
  const RangeErr = RangeError;
  const MAX_ERROR_LINES = 5;
  const MAX_PREVIEW_CHARS = 80;

  function throwInvalid(name, expected, code = "ERR_INVALID_ARG_TYPE") {
    const error = code === "ERR_OUT_OF_RANGE"
      ? new RangeErr(`${name} must be ${expected}`)
      : new TypeErr(`${name} must be ${expected}`);
    error.code = code;
    throw error;
  }

  function recordError(message) {
    if (reportError !== null) {
      apply(reportError, undefined, [message]);
    }
  }

  function failArg(name, expected, code = "ERR_INVALID_ARG_TYPE") {
    if (reportError !== null) {
      recordError(`replaceText: ${name} must be ${expected}`);
      return false;
    }
    throwInvalid(name, expected, code);
  }

  function previewText(text) {
    if (text.length <= MAX_PREVIEW_CHARS) return stringify(text);
    let end = MAX_PREVIEW_CHARS;
    const last = apply(charCodeAt, text, [end - 1]);
    if (last >= 0xd800 && last <= 0xdbff) end--;
    return `${stringify(apply(slice, text, [0, end]))}...`;
  }

  function parseExpected(opts) {
    if (opts === undefined) return 1;
    if (opts === null || typeof opts !== "object" || isArray(opts)) {
      failArg("options", "an object");
      return 0;
    }
    const keys = ownKeys(opts);
    for (let i = 0; i < keys.length; i++) {
      if (keys[i] !== "expected") {
        failArg(keys[i], "a supported option", "ERR_INVALID_ARG_VALUE");
        return 0;
      }
    }
    if (!hasOwn(opts, "expected") || opts.expected === undefined) return 1;
    const expected = opts.expected;
    if (typeof expected !== "number") {
      failArg("expected", "a number");
      return 0;
    }
    if (!isSafeInteger(expected) || expected < 1) {
      failArg("expected", "a positive safe integer", "ERR_OUT_OF_RANGE");
      return 0;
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
    if (typeof content !== "string") {
      throwInvalid("content", "a string");
    }
    if (typeof oldText !== "string") {
      failArg("oldText", "a string");
      return content;
    }
    if (oldText.length === 0) {
      failArg("oldText", "a non-empty string", "ERR_INVALID_ARG_VALUE");
      return content;
    }
    if (typeof newText !== "string") {
      failArg("newText", "a string");
      return content;
    }
    const expected = parseExpected(options);
    if (expected === 0) return content;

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
      if (reportError !== null) {
        const noun = expected === 1 ? "match" : "matches";
        const preview = previewText(oldText);
        let message;
        if (count === 0) {
          message = `replaceText: oldText not found (expected ${expected} ${noun}): ${preview}`;
        } else {
          const shown = count < MAX_ERROR_LINES ? count : MAX_ERROR_LINES;
          const lineNoun = shown === 1 ? "line" : "lines";
          const suffix = count > MAX_ERROR_LINES ? ", ..." : "";
          const lines = matchLines(content, matches, shown);
          message = `replaceText: expected ${expected} ${noun}, found ${count} (${lineNoun} ${lines}${suffix}): ${preview}`;
        }
        recordError(message);
      }
      return content;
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
