(() => {
  const report = globalThis.__reportHelper;
  const reportError =
    typeof globalThis.utils === "function" ? globalThis.utils : null;
  const indexOf = String.prototype.indexOf;
  const slice = String.prototype.slice;
  const charCodeAt = String.prototype.charCodeAt;
  const startsWith = String.prototype.startsWith;
  const endsWith = String.prototype.endsWith;
  const trimStart = String.prototype.trimStart;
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

  function parsePositiveIntOption(opts, name) {
    if (!hasOwn(opts, name) || opts[name] === undefined) return undefined;
    const value = opts[name];
    if (typeof value !== "number") {
      failArg(name, "a number");
      return 0;
    }
    if (!isSafeInteger(value) || value < 1) {
      failArg(name, "a positive safe integer", "ERR_OUT_OF_RANGE");
      return 0;
    }
    return value;
  }

  function parseOptions(opts) {
    if (opts === undefined) {
      return { __proto__: null, expected: 1, start: undefined, end: undefined };
    }
    if (opts === null || typeof opts !== "object" || isArray(opts)) {
      failArg("options", "an object");
      return null;
    }
    const keys = ownKeys(opts);
    for (let i = 0; i < keys.length; i++) {
      const key = keys[i];
      if (key !== "expected" && key !== "start" && key !== "end") {
        failArg(key, "a supported option", "ERR_INVALID_ARG_VALUE");
        return null;
      }
    }
    const expectedOpt = parsePositiveIntOption(opts, "expected");
    if (expectedOpt === 0) return null;
    const start = parsePositiveIntOption(opts, "start");
    if (start === 0) return null;
    const end = parsePositiveIntOption(opts, "end");
    if (end === 0) return null;
    if (start !== undefined && end !== undefined && start > end) {
      failArg("start", `<= end (${end})`, "ERR_OUT_OF_RANGE");
      return null;
    }
    return {
      __proto__: null,
      expected: expectedOpt === undefined ? 1 : expectedOpt,
      start,
      end,
    };
  }

  function createLineScanner(content) {
    let nextLf = apply(indexOf, content, ["\n", 0]);
    let nextCr = apply(indexOf, content, ["\r", 0]);
    return function nextLineEnd(pos) {
      if (nextLf !== -1 && nextLf < pos) {
        nextLf = apply(indexOf, content, ["\n", pos]);
      }
      if (nextCr !== -1 && nextCr < pos) {
        nextCr = apply(indexOf, content, ["\r", pos]);
      }
      if (nextCr === -1) return nextLf === -1 ? -1 : nextLf + 1;
      if (nextLf === -1 || nextCr < nextLf) {
        return nextCr + 1 === nextLf ? nextLf + 1 : nextCr + 1;
      }
      return nextLf + 1;
    };
  }

  function resolveLineWindow(content, startOpt, endOpt) {
    const len = content.length;
    if (startOpt === undefined && endOpt === undefined) {
      return { __proto__: null, windowStart: 0, windowEnd: len, rangeLabel: "" };
    }

    const startLine = startOpt === undefined ? 1 : startOpt;
    let lineCount = 0;
    let windowStart = 0;
    let windowEnd = len;

    if (len > 0) {
      lineCount = 1;
      let pos = 0;
      const nextLineEnd = createLineScanner(content);
      while (pos < len) {
        const nextPos = nextLineEnd(pos);
        if (nextPos === -1) break;
        if (endOpt !== undefined && lineCount === endOpt) {
          windowEnd = nextPos;
          break;
        }
        if (nextPos === len) break;
        lineCount++;
        if (lineCount === startLine) {
          windowStart = nextPos;
        }
        pos = nextPos;
      }
    }

    if (startOpt !== undefined && startOpt > lineCount) {
      failArg("start", `within file line count (${lineCount})`, "ERR_OUT_OF_RANGE");
      return null;
    }
    if (endOpt !== undefined && endOpt > lineCount) {
      failArg("end", `within file line count (${lineCount})`, "ERR_OUT_OF_RANGE");
      return null;
    }

    const endLine = endOpt === undefined ? lineCount : endOpt;
    const rangeLabel =
      startLine === endLine
        ? ` in line ${startLine}`
        : ` in lines ${startLine}-${endLine}`;
    return { __proto__: null, windowStart, windowEnd, rangeLabel };
  }

  function matchLines(content, offsets, limit) {
    let line = 1;
    let pos = 0;
    let out = "";
    const nextLineEnd = createLineScanner(content);
    for (let i = 0; i < limit; i++) {
      const target = offsets[i];
      while (pos < target) {
        const nextPos = nextLineEnd(pos);
        if (nextPos === -1 || nextPos > target) break;
        line++;
        pos = nextPos;
      }
      out += i === 0 ? `${line}` : `, ${line}`;
    }
    return out;
  }

  function diagnosticLines(text, limit) {
    const lines = { __proto__: null, length: 0 };
    const nextLineEnd = createLineScanner(text);
    let pos = 0;
    while (pos < text.length) {
      if (lines.length === limit) return null;
      const next = nextLineEnd(pos);
      const end = next === -1 ? text.length : next;
      let split = end;
      if (next !== -1) {
        split--;
        if (split > pos && text[split - 1] === "\r") split--;
      }
      const raw = apply(slice, text, [pos, split]);
      lines[lines.length++] = {
        raw,
        body: apply(trimStart, raw, []),
        eol: apply(slice, text, [split, end]),
      };
      pos = end;
    }
    return lines;
  }

  function driftAt(lines, start, wanted) {
    let indent = false;
    let crlf = false;
    for (let i = 0; i < wanted.length; i++) {
      const actual = lines[start + i];
      const old = wanted[i];
      // A literal can begin or end mid-line. Only strip indentation at
      // a real line start, never to explain a match inside another word.
      if (!old.eol) {
        if (!apply(startsWith, actual.body, [old.body])) return "";
        if (!apply(startsWith, actual.raw, [old.raw])) indent = true;
        break;
      }
      if (actual.eol !== old.eol) {
        if (!actual.eol || actual.eol === "\r" || old.eol === "\r") return "";
        crlf = true;
      }
      if (i === 0 && apply(endsWith, actual.raw, [old.raw])) continue;
      if (actual.body !== old.body) return "";
      if (actual.raw !== old.raw) indent = true;
    }
    return indent ? (crlf ? "indentation/CRLF" : "indentation") : "CRLF";
  }

  function inspectHint(path, line) {
    if (typeof path !== "string" || !path.length || path.length > 160 ||
        path[0] === "-" || apply(indexOf, path, ["'"]) !== -1 ||
        apply(indexOf, path, ["\n"]) !== -1 || apply(indexOf, path, ["\r"]) !== -1) return "";
    return `; mcat '${path}' ${line}:${line}`;
  }

  function missHint(content, oldText, { windowStart, windowEnd }, firstLine, path) {
    // Bound both the slice and the number of candidate line comparisons.
    if (windowEnd - windowStart > 128 * 1024 || oldText.length > 8 * 1024) return "";
    const wanted = diagnosticLines(oldText, 64);
    if (!wanted) return "";
    // A single unindented fragment would already match inside indentation.
    const first = wanted[0];
    if (!first.eol && !first.body) return "";
    const lines = diagnosticLines(apply(slice, content, [windowStart, windowEnd]), 4096);
    if (!lines) return "";

    for (let i = 0; i <= lines.length - wanted.length; i++) {
      const cause = driftAt(lines, i, wanted);
      if (cause) return `; line ${firstLine + i} matches ignoring ${cause}` + inspectHint(path, firstLine + i);
    }
    if (wanted.length === 1) {
      // Require a unique shared prefix, never a best guess among tied lines.
      let best = 5;
      let at = -1;
      for (let i = 0; i < lines.length; i++) {
        const actual = lines[i].body;
        let j = 0;
        while (j < first.body.length && j < actual.length && first.body[j] === actual[j]) j++;
        if (j === best) at = -1;
        if (j > best) {
          best = j;
          at = i;
        }
      }
      if (at < 0) return "";
      return `; similar line ${firstLine + at}: ${previewText(lines[at].raw)}` + inspectHint(path, firstLine + at);
    }

    // Only suggest lines that identify one location within this window.
    const positions = { __proto__: null };
    for (let i = 0; i < lines.length; i++) {
      const key = lines[i].body;
      positions[key] = hasOwn(positions, key) ? -1 : i;
    }
    let anchor = -1;
    let offset = 0;
    for (let i = 0; i < wanted.length; i++) {
      const key = wanted[i].body;
      if (key.length >= 4 && positions[key] >= 0 &&
          (anchor === -1 || key.length > lines[anchor].body.length)) {
        anchor = positions[key];
        offset = i;
      }
    }
    if (anchor === -1) return "";
    const hint = `; nearest anchor at line ${firstLine + anchor}: ${previewText(lines[anchor].raw)}`;
    const start = anchor - offset;
    if (start >= 0 && start + wanted.length <= lines.length) {
      for (let i = 0; i < wanted.length; i++) {
        const actual = lines[start + i];
        if (actual.body !== wanted[i].body) {
          const line = firstLine + start + i;
          return hint + `; line ${line} has ${previewText(actual.raw)}` + inspectHint(path, line);
        }
      }
    }
    return hint + inspectHint(path, firstLine + anchor);
  }

  function replaceText(content, oldText, newText, options) {
    report?.("js.utils.replaceText");
    return replaceLiteral(content, oldText, newText, options);
  }

  function replaceLiteral(content, oldText, newText, options, path) {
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
    const parsed = parseOptions(options);
    if (parsed === null) return content;
    const expected = parsed.expected;
    const lineWindow = resolveLineWindow(content, parsed.start, parsed.end);
    if (lineWindow === null) return content;

    const matches = { __proto__: null };
    let stored = 0;
    let count = 0;
    const maxStart = lineWindow.windowEnd - oldText.length;
    let pos = lineWindow.windowStart;
    while (pos <= maxStart) {
      const idx = apply(indexOf, content, [oldText, pos]);
      if (idx === -1 || idx > maxStart) break;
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
        const rangeLabel = lineWindow.rangeLabel;
        let message;
        if (count === 0) {
          message = `replaceText: oldText not found${rangeLabel} (expected ${expected} ${noun}): ${preview}`;
          message += missHint(content, oldText, lineWindow, parsed.start ?? 1, path);
        } else {
          const shown = count < MAX_ERROR_LINES ? count : MAX_ERROR_LINES;
          const lineNoun = shown === 1 ? "line" : "lines";
          const suffix = count > MAX_ERROR_LINES ? ", ..." : "";
          const lines = matchLines(content, matches, shown);
          message = `replaceText: expected ${expected} ${noun}, found ${count}${rangeLabel} (${lineNoun} ${lines}${suffix}): ${preview}`;
          message += inspectHint(path, matchLines(content, matches, 1));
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

  const recordUnchanged = fsInternal.recordUnchanged;
  const readStrictUtf8 = fsInternal.readStrictUtf8;

  function createReplaceFile(writeFile) {
    return async function replaceFile(path, transformOrOldText, newText, options) {
      report?.("js.utils.replaceFile");
      const content = await readStrictUtf8(path);
      const next = typeof transformOrOldText === "function"
        ? await transformOrOldText(content)
        : replaceLiteral(content, transformOrOldText, newText, options, path);
      if (typeof next !== "string") throwInvalid("transform result", "a string");
      if (next === content) {
        if (recordUnchanged !== undefined) await recordUnchanged(path);
      } else {
        await writeFile(path, next);
      }
    };
  }

  async function updateJson(path, updater) {
    report?.("js.utils.updateJson");
    if (typeof updater !== "function") throw new TypeError("updater must be a function");
    const current = JSON.parse(await fs.readFile(path, "utf8"));
    const next = await updater(current);
    const serialized = JSON.stringify(next, null, 2);
    if (serialized === undefined) throw new TypeError("updater must return a JSON value");
    await fs.writeFile(path, serialized + "\n");
  }

  globalThis.utils = {
    replaceText,
    replaceFile: createReplaceFile(fs.writeFile),
    updateJson,
  };
  return createReplaceFile;
})();
