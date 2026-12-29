(() => {
  const report = globalThis.__reportHelper;
  const invoke = globalThis.fs;

  function invalid(name, expected, code = "ERR_INVALID_ARG_TYPE") {
    const error = code === "ERR_OUT_OF_RANGE"
      ? new RangeError(`${name} must be ${expected}`)
      : new TypeError(`${name} must be ${expected}`);
    error.code = code;
    throw error;
  }

  function string(value, name) {
    if (typeof value !== "string") invalid(name, "a string");
    // JSON escapes lone surrogates, but Node encodes them as U+FFFD.
    return value.toWellFormed();
  }

  function path(value, name = "path") {
    value = string(value, name);
    if (value.includes("\0")) invalid(name, "free of null bytes", "ERR_INVALID_ARG_VALUE");
    return value;
  }

  function options(value, keys, allowNull = false) {
    if (value === undefined || (allowNull && value === null)) return {};
    if (value === null || typeof value !== "object" || Array.isArray(value)) {
      invalid("options", "an object");
    }
    for (const key of Object.keys(value)) {
      if (!keys.includes(key)) invalid(key, "a supported option", "ERR_INVALID_ARG_VALUE");
    }
    return value;
  }

  function normalizeEncoding(value) {
    if (typeof value !== "string") return undefined;
    const normalized = value.toLowerCase();
    if (normalized === "utf8" || normalized === "utf-8") return "utf8";
    if (normalized === "base64") return "base64";
    return undefined;
  }

  function boolean(value, name) {
    if (value === undefined) return false;
    if (typeof value !== "boolean") invalid(name, "a boolean");
    return value;
  }

  function fileMode(mode) {
    if (typeof mode === "string") {
      if (!/^[0-7]+$/.test(mode)) invalid("mode", "an octal string", "ERR_INVALID_ARG_VALUE");
      mode = Number.parseInt(mode, 8);
    }
    if (typeof mode !== "number") invalid("mode", "a number or octal string");
    if (!Number.isInteger(mode) || mode < 0 || mode > 0xffffffff) {
      invalid("mode", "an unsigned 32-bit integer", "ERR_OUT_OF_RANGE");
    }
    return mode;
  }

  class SystemError extends Error {
    constructor({ message, code, errno, syscall, path }) {
      super(message);
      this.code = code;
      Object.defineProperty(this, "name", {
        value: "SystemError", writable: true, configurable: true,
      });
      const info = { code: "EISDIR", message: "is a directory", path, syscall, errno };
      Object.defineProperty(this, "info", {
        value: info, enumerable: true, configurable: true,
      });
      for (const key of ["errno", "syscall"]) {
        Object.defineProperty(this, key, {
          get: () => info[key], set: (value) => { info[key] = value; },
          enumerable: true, configurable: true,
        });
      }
      Object.defineProperty(this, "path", {
        get: () => info.path == null ? info.path : info.path.toString(),
        set: (value) => { info.path = value ? value.toString() : undefined; },
        enumerable: true, configurable: true,
      });
      // Node includes the code in the default stack heading but not in name.
      if (Error.prepareStackTrace === undefined) {
        this.name = `SystemError [${code}]`;
        void this.stack;
        this.name = "SystemError";
      }
    }

    toString() {
      return `${this.name} [${this.code}]: ${this.message}`;
    }
  }

  async function call(op, fields) {
    const result = await invoke({ __proto__: null, op, ...fields });
    if (result.error) {
      if (result.error.code === "ERR_FS_EISDIR") throw new SystemError(result.error);
      const { message, code, errno, syscall, path, dest } = result.error;
      const error = new Error(message);
      if (errno !== undefined) error.errno = errno;
      error.code = code;
      if (syscall !== undefined) error.syscall = syscall;
      if (path !== undefined) error.path = path;
      if (dest !== undefined) error.dest = dest;
      throw error;
    }
    return result.value ?? undefined;
  }

  globalThis.fs = {
    async readFile(file, opts) {
      report?.("js.fs.readFile");
      let encoding;
      if (typeof opts === "string") {
        encoding = normalizeEncoding(opts);
        if (!encoding) invalid("encoding", '"utf8", "utf-8", or "base64"', "ERR_INVALID_ARG_VALUE");
      } else if (opts === undefined || opts === null) {
        invalid("encoding", '"utf8", "utf-8", or "base64"', "ERR_INVALID_ARG_VALUE");
      } else if (typeof opts === "object" && !Array.isArray(opts)) {
        const { encoding: raw } = options(opts, ["encoding"]);
        encoding = normalizeEncoding(raw);
        if (!encoding) invalid("encoding", '"utf8", "utf-8", or "base64"', "ERR_INVALID_ARG_VALUE");
      } else {
        invalid("options", "an encoding string or object");
      }
      const payload = { path: path(file) };
      if (encoding === "base64") payload.encoding = "base64";
      return call("readFile", payload);
    },
    async writeFile(file, data, opts) {
      report?.("js.fs.writeFile");
      let encoding;
      let flag = "w";
      let mode;
      if (typeof opts === "string") {
        encoding = opts;
      } else {
        ({ encoding, flag = "w", mode } = options(opts, ["encoding", "flag", "mode"], true));
        if (mode !== undefined) mode = fileMode(mode);
      }
      let normalizedEncoding;
      if (encoding !== undefined && encoding !== null) {
        normalizedEncoding = normalizeEncoding(encoding);
        if (!normalizedEncoding) {
          invalid("encoding", '"utf8", "utf-8", or "base64"', "ERR_INVALID_ARG_VALUE");
        }
      }
      if (flag !== "w" && flag !== "wx") invalid("flag", '"w" or "wx"', "ERR_INVALID_ARG_VALUE");
      const payload = { path: path(file), flag };
      // Replay removes binary globals. Text writes must not consult them.
      if (typeof data === "string") {
        if (normalizedEncoding === "base64") {
          payload.data = data;
          payload.encoding = "base64";
        } else {
          payload.data = data.toWellFormed();
        }
      } else if (ArrayBuffer.isView(data)) {
        const bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
        payload.data = bytes.toBase64();
        payload.encoding = "base64";
      } else {
        invalid("data", "a string or ArrayBufferView");
      }
      if (mode !== undefined) payload.mode = mode;
      return call("writeFile", payload);
    },
    async rename(oldPath, newPath) {
      report?.("js.fs.rename");
      return call("rename", { oldPath: path(oldPath, "oldPath"), newPath: path(newPath, "newPath") });
    },
    async copyFile(src, dest) {
      report?.("js.fs.copyFile");
      if (arguments.length > 2) invalid("copyFile", "called with two paths", "ERR_INVALID_ARG_VALUE");
      return call("copyFile", { src: path(src, "src"), dest: path(dest, "dest") });
    },
    async rm(file, opts) {
      report?.("js.fs.rm");
      file = path(file);
      const { recursive, force } = options(opts, ["recursive", "force"]);
      return call("rm", { path: file, recursive: boolean(recursive, "recursive"), force: boolean(force, "force") });
    },
    async mkdir(file, opts) {
      report?.("js.fs.mkdir");
      file = path(file);
      let recursive;
      let mode;
      if (typeof opts === "number" || typeof opts === "string") {
        mode = fileMode(opts);
      } else {
        ({ recursive, mode } = options(opts, ["recursive", "mode"], true));
        if (mode !== undefined) mode = fileMode(mode);
      }
      const payload = { path: file, recursive: boolean(recursive, "recursive") };
      if (mode !== undefined) payload.mode = mode;
      return call("mkdir", payload);
    },
    async chmod(file, mode) {
      report?.("js.fs.chmod");
      return call("chmod", { path: path(file), mode: fileMode(mode) });
    },
  };

  // Internal to utils.replaceFile.
  return {
    __proto__: null,
    // Receipt for a text transform that skipped writeFile.
    recordUnchanged: (file) => call("recordUnchanged", { path: path(file) }),
    // Unlike readFile, reject bytes that are not valid UTF-8 rather than
    // decoding them to U+FFFD, which a rewrite would persist.
    readStrictUtf8: (file) => call("readFile", { path: path(file), strictUtf8: true }),
  };
})();
