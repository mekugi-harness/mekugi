import { parse as parseJs, type AnyNode } from "acorn";
import { walk } from "estree-walker";
import { parse as parseShell, quote as quoteShell, type ParseEntry } from "shell-quote";
import { commandTail, parseCommandLineRange } from "./command";
import type { Read, Value } from "./protocol";

export interface AcpEmittedFigure {
  id: string;
  label?: string;
}

export interface AcpMcpMeta {
  server?: string;
  tool: string;
  args?: Record<string, unknown>;
}

export interface AcpCodeModeOutputParsed {
  durationMs?: number;
  scriptFailed: boolean;
  errorText?: string;
  outputText?: string;
  figures: AcpEmittedFigure[];
}

export interface AcpCodeModeCell {
  mode: "exec" | "wait";
  code?: string;
  cellId?: string;
  workdir?: string;
  box?: string;
  stdout?: string;
  stderr?: string;
  exitCode?: number;
  durationMs?: number;
  scriptFailed?: boolean;
  errorText?: string;
  figures?: AcpEmittedFigure[];
  summary: string;
}

export interface AcpDiffLike {
  path: string;
  diff: string;
}

const WALL_TIME_RE = /^Wall time:\s*([0-9]+(?:\.[0-9]+)?)\s*seconds\s*$/;
const FIGURE_SAVED_RE =
  /^Figure saved\.\s+Embed it in your reply on its own line as\s+\[([^\]]*)\]\(mekugi:figure\/([A-Za-z0-9_-]{4,64})\)\.?\s*$/;
const FIGURE_PLACEHOLDER_RE = /^\[figure:\s*[a-z0-9_-]+\]\s*$/i;

export function asJsonRecord(value: unknown): Record<string, unknown> | undefined {
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (trimmed.startsWith("{")) {
      try {
        const parsed = JSON.parse(trimmed) as unknown;
        if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
          return parsed as Record<string, unknown>;
        }
      } catch {
        return undefined;
      }
    }
    return undefined;
  }
  if (value && typeof value === "object" && !Array.isArray(value)) {
    return value as Record<string, unknown>;
  }
  return undefined;
}

export function extractMcpEnvelope(rawInput: unknown): {
  server?: string;
  tool?: string;
  args?: Record<string, unknown>;
} {
  const outer = asJsonRecord(rawInput);
  if (!outer) return {};
  const server =
    typeof outer.ServerName === "string"
      ? outer.ServerName
      : typeof outer.serverName === "string"
        ? outer.serverName
        : typeof outer.server === "string"
          ? outer.server
          : undefined;
  const tool =
    typeof outer.ToolName === "string"
      ? outer.ToolName
      : typeof outer.toolName === "string"
        ? outer.toolName
        : typeof outer.tool === "string"
          ? outer.tool
          : undefined;
  const args =
    asJsonRecord(outer.Arguments) ??
    asJsonRecord(outer.arguments) ??
    asJsonRecord(outer.args) ??
    outer;
  return { server, tool, args };
}

export function parseCodeModeOutput(raw: string | undefined): AcpCodeModeOutputParsed {
  if (!raw) return { scriptFailed: false, figures: [] };

  const figures: AcpEmittedFigure[] = [];
  const seenFigs = new Set<string>();
  const addFigure = (id: string, label?: string) => {
    if (seenFigs.has(id)) return;
    seenFigs.add(id);
    figures.push({ id, label: label?.trim() || undefined });
  };

  const rawLines = raw.replace(/\r\n/g, "\n").split("\n");
  let idx = 0;
  let durationMs: number | undefined;
  let scriptFailed = false;
  const errorLines: string[] = [];
  let inOutput = false;
  let sawHeader = false;
  const outputLines: string[] = [];

  if (idx < rawLines.length) {
    const wall = WALL_TIME_RE.exec(rawLines[idx].trim());
    if (wall) {
      durationMs = Math.round(Number.parseFloat(wall[1]) * 1000);
      sawHeader = true;
      idx++;
    }
  }

  if (sawHeader && idx < rawLines.length) {
    const statusLine = rawLines[idx].trim();
    if (statusLine === "Script completed") {
      idx++;
    } else if (statusLine === "Script failed:") {
      scriptFailed = true;
      idx++;
      while (idx < rawLines.length) {
        const line = rawLines[idx];
        if (line === "Output:" || line === "Output (continued):") break;
        errorLines.push(line);
        idx++;
      }
    } else if (
      statusLine.startsWith("Script running with cell ID ") ||
      statusLine.startsWith("Script terminated (cell ID ")
    ) {
      outputLines.push(statusLine);
      idx++;
    }
  }

  if (
    idx < rawLines.length &&
    (rawLines[idx] === "Output:" || rawLines[idx] === "Output (continued):")
  ) {
    inOutput = true;
    idx++;
  }

  const remaining = sawHeader || inOutput ? rawLines.slice(idx) : rawLines;
  for (const line of remaining) {
    const figSaved = FIGURE_SAVED_RE.exec(line.trim());
    if (figSaved) {
      addFigure(figSaved[2], figSaved[1]);
      continue;
    }
    if (FIGURE_PLACEHOLDER_RE.test(line.trim())) {
      continue;
    }
    if (scriptFailed && line.trim() === "Script error:") {
      // Drop duplicated "Script error:" trailer when errorLines already captured it.
      if (errorLines.length) break;
    }
    outputLines.push(line);
  }

  const errorText = errorLines.join("\n").trim() || undefined;
  const outputText = outputLines.join("\n").trim() || undefined;
  return { durationMs, scriptFailed, errorText, outputText, figures };
}

function cleanLines(text: string | undefined): string[] | undefined {
  if (!text) return undefined;
  const nonEmpty = text
    .replace(/\r\n/g, "\n")
    .split("\n")
    .map((l) => l.trimEnd());
  while (nonEmpty.length && !nonEmpty[0].trim()) nonEmpty.shift();
  while (nonEmpty.length && !nonEmpty.at(-1)?.trim()) nonEmpty.pop();
  return nonEmpty.length ? nonEmpty : undefined;
}

function headLines(text: string | undefined, maxLines = 8): string[] | undefined {
  return cleanLines(text)?.slice(0, maxLines);
}

function tailLines(text: string | undefined, maxLines = 5): string[] | undefined {
  return cleanLines(text)?.slice(-maxLines);
}

export function formatCommandTail(
  output: string | undefined,
): Pick<Value, "tail" | "tailOmitted" | "tailClipped"> {
  if (!output) return {};
  const { tail, tailOmitted, tailClipped } = commandTail(output);
  return {
    tail,
    tailOmitted: tailOmitted || undefined,
    tailClipped: tailClipped || undefined,
  };
}

// Single-line JSON blobs or long single-line dumps from JS `text(JSON.stringify(...))`
// would otherwise force ValueRow to render an open inline code block under an unrelated row.
function shouldShowInlineTail(
  formatted: Pick<Value, "tail" | "tailOmitted" | "tailClipped">,
  forceQuietSingleLine: boolean,
): boolean {
  if (!formatted.tail?.length) return false;
  if (formatted.tail.length > 1 || (formatted.tailOmitted ?? 0) > 0) return true;
  if (forceQuietSingleLine) return false;
  const line = formatted.tail[0].trim();
  if (formatted.tailClipped || line.length > 120) return false;
  if ((line.startsWith("{") && line.includes(":")) || (line.startsWith("[") && line.length > 60)) {
    return false;
  }
  return true;
}

type ExtractedAction =
  | { index: number; kind: "command"; cmd: string; workdir?: string }
  | {
      index: number;
      kind: "fs";
      verb: "Read" | "Edit" | "Delete" | "Move";
      path: string;
    };

interface AnalyzedScript {
  actions: ExtractedAction[];
  hasDynamicExec: boolean;
  hasFigureHelp: boolean;
  hasFigureCall: boolean;
  hasTextSummary: boolean;
}

type AstNode = AnyNode & { start?: number; end?: number };

function unwrapChain(node: AstNode | null | undefined): AstNode | undefined {
  if (!node) return undefined;
  return node.type === "ChainExpression" ? (node.expression as AstNode) : node;
}

function memberKey(node: AstNode): string | undefined {
  if (node.type !== "MemberExpression") return undefined;
  if (!node.computed && node.property.type === "Identifier") {
    return node.property.name;
  }
  if (
    node.computed &&
    node.property.type === "Literal" &&
    typeof node.property.value === "string"
  ) {
    return node.property.value;
  }
  return undefined;
}

function propertyKey(prop: AstNode): string | undefined {
  if (prop.type !== "Property") return undefined;
  if (!prop.computed && prop.key.type === "Identifier") return prop.key.name;
  if (prop.key.type === "Literal" && typeof prop.key.value === "string") return prop.key.value;
  return undefined;
}

function objectProperty(obj: AstNode, name: string): AstNode | undefined {
  if (obj.type !== "ObjectExpression") return undefined;
  for (const prop of obj.properties) {
    if (prop.type === "Property" && propertyKey(prop as AstNode) === name) {
      return prop.value as AstNode;
    }
  }
  return undefined;
}

function isMemberCall(callee: AstNode | undefined, objectName: string, propName: string): boolean {
  const target = unwrapChain(callee);
  if (!target || target.type !== "MemberExpression") return false;
  if (target.object.type !== "Identifier" || target.object.name !== objectName) return false;
  return memberKey(target) === propName;
}

function evalStaticString(
  node: AstNode | null | undefined,
  bindings: ReadonlyMap<string, string>,
): string | undefined {
  if (!node) return undefined;
  if (node.type === "Literal" && typeof node.value === "string") {
    return node.value;
  }
  if (node.type === "Identifier") {
    return bindings.get(node.name);
  }
  if (node.type === "TemplateLiteral") {
    let out = "";
    for (let i = 0; i < node.quasis.length; i++) {
      out += node.quasis[i].value.cooked ?? node.quasis[i].value.raw;
      if (i < node.expressions.length) {
        const part = evalStaticString(node.expressions[i] as AstNode, bindings);
        if (part === undefined) return undefined;
        out += part;
      }
    }
    return out;
  }
  if (node.type === "BinaryExpression" && node.operator === "+") {
    const left = evalStaticString(node.left as AstNode, bindings);
    const right = evalStaticString(node.right as AstNode, bindings);
    if (left !== undefined && right !== undefined) return left + right;
  }
  return undefined;
}

function isExecWrapperFunction(fn: AstNode, paramName: string): boolean {
  let delegates = false;
  walk(fn as never, {
    enter(node) {
      const n = node as unknown as AstNode;
      if (n.type !== "CallExpression") return;
      if (!isMemberCall(n.callee as AstNode, "tools", "exec_command")) return;
      const arg0 = n.arguments[0] as AstNode | undefined;
      if (!arg0 || arg0.type !== "ObjectExpression") return;
      const cmdVal = objectProperty(arg0, "cmd");
      if (cmdVal?.type === "Identifier" && cmdVal.name === paramName) {
        delegates = true;
      }
    },
  });
  return delegates;
}

function analyzeCodeModeScript(code: string): AnalyzedScript {
  let program: AnyNode;
  try {
    program = parseJs(code, {
      ecmaVersion: "latest",
      sourceType: "module",
      allowAwaitOutsideFunction: true,
      allowReturnOutsideFunction: true,
    });
  } catch {
    return {
      actions: [],
      hasDynamicExec: false,
      hasFigureHelp: false,
      hasFigureCall: false,
      hasTextSummary: false,
    };
  }

  const bindings = new Map<string, string>();
  const wrapperNames = new Set<string>();
  const wrapperNodes = new Set<AstNode>();

  // Pass 1: collect top-level static string bindings and exec_command helper wrappers.
  walk(program as never, {
    enter(node) {
      const n = node as unknown as AstNode;
      if (n.type === "VariableDeclarator" && n.id.type === "Identifier" && n.init) {
        const init = n.init as AstNode;
        const val = evalStaticString(init, bindings);
        if (val !== undefined && !bindings.has(n.id.name)) {
          bindings.set(n.id.name, val);
          return;
        }
        if (
          (init.type === "ArrowFunctionExpression" || init.type === "FunctionExpression") &&
          init.params.length >= 1 &&
          init.params[0].type === "Identifier" &&
          isExecWrapperFunction(init, init.params[0].name)
        ) {
          wrapperNames.add(n.id.name);
          wrapperNodes.add(init);
        }
      } else if (
        n.type === "FunctionDeclaration" &&
        n.id?.type === "Identifier" &&
        n.params.length >= 1 &&
        n.params[0].type === "Identifier" &&
        isExecWrapperFunction(n, n.params[0].name)
      ) {
        wrapperNames.add(n.id.name);
        wrapperNodes.add(n);
      }
    },
  });

  const actions: ExtractedAction[] = [];
  let hasDynamicExec = false;
  let hasFigureHelp = false;
  let hasFigureCall = false;
  let hasTextSummary = false;

  // Pass 2: walk CallExpressions in AST source order (skipping wrapper bodies).
  walk(program as never, {
    enter(node) {
      const n = node as unknown as AstNode;
      if (wrapperNodes.has(n)) {
        this.skip();
        return;
      }
      if (n.type !== "CallExpression") return;

      const callee = unwrapChain(n.callee as AstNode);
      if (!callee) return;
      const index = n.start ?? actions.length;

      if (isMemberCall(callee, "figure", "help")) {
        hasFigureHelp = true;
        return;
      }
      if (callee.type === "Identifier" && callee.name === "figure") {
        hasFigureCall = true;
        return;
      }
      if (callee.type === "Identifier" && callee.name === "text") {
        hasTextSummary = true;
        return;
      }

      if (isMemberCall(callee, "tools", "exec_command")) {
        const arg0 = n.arguments[0] as AstNode | undefined;
        if (arg0?.type === "ObjectExpression") {
          const workdir = evalStaticString(objectProperty(arg0, "workdir"), bindings);
          const cmdProp = objectProperty(arg0, "cmd");
          const cmd = evalStaticString(cmdProp, bindings);
          if (cmd !== undefined) {
            actions.push({ index, kind: "command", cmd, workdir });
            return;
          }
          const argvProp = objectProperty(arg0, "argv");
          if (argvProp?.type === "ArrayExpression") {
            const parts: string[] = [];
            let ok = true;
            for (const el of argvProp.elements) {
              const s = evalStaticString(el as AstNode | null, bindings);
              if (s === undefined) {
                ok = false;
                break;
              }
              parts.push(s);
            }
            if (ok && parts.length) {
              actions.push({ index, kind: "command", cmd: quoteShell(parts), workdir });
              return;
            }
          }
        }
        hasDynamicExec = true;
        return;
      }

      if (callee.type === "Identifier" && wrapperNames.has(callee.name)) {
        const arg0 = n.arguments[0] as AstNode | undefined;
        const cmd = evalStaticString(arg0, bindings);
        if (cmd !== undefined) {
          actions.push({ index, kind: "command", cmd });
        } else {
          hasDynamicExec = true;
        }
        return;
      }

      // Extract native `fs.*` and `utils.*` file operations so mixed JS cells show
      // their actual file reads/edits instead of hiding them behind shell calls.
      if (isMemberCall(callee, "fs", "readFile")) {
        const path = evalStaticString(n.arguments[0] as AstNode | undefined, bindings);
        if (path) actions.push({ index, kind: "fs", verb: "Read", path });
        return;
      }
      if (
        isMemberCall(callee, "fs", "writeFile") ||
        isMemberCall(callee, "utils", "replaceFile") ||
        isMemberCall(callee, "utils", "updateJson")
      ) {
        const path = evalStaticString(n.arguments[0] as AstNode | undefined, bindings);
        if (path) actions.push({ index, kind: "fs", verb: "Edit", path });
        return;
      }
      if (isMemberCall(callee, "fs", "copyFile")) {
        const dest = evalStaticString(n.arguments[1] as AstNode | undefined, bindings);
        if (dest) actions.push({ index, kind: "fs", verb: "Edit", path: dest });
        return;
      }
      if (isMemberCall(callee, "fs", "rm")) {
        const path = evalStaticString(n.arguments[0] as AstNode | undefined, bindings);
        if (path) actions.push({ index, kind: "fs", verb: "Delete", path });
        return;
      }
      if (isMemberCall(callee, "fs", "rename")) {
        const oldPath = evalStaticString(n.arguments[0] as AstNode | undefined, bindings);
        const newPath = evalStaticString(n.arguments[1] as AstNode | undefined, bindings);
        if (oldPath && newPath) {
          actions.push({ index, kind: "fs", verb: "Move", path: `${oldPath} => ${newPath}` });
        }
      }
    },
  });

  actions.sort((a, b) => a.index - b.index);
  return { actions, hasDynamicExec, hasFigureHelp, hasFigureCall, hasTextSummary };
}

export interface ParsedShellSegment {
  display: string;
  primaryTokens: string[];
  hasWriteOrComplexOp: boolean;
}

const SHELL_CONTROL_WORDS = new Set(["for", "while", "until", "if", "case", "select", "function"]);
const WRITE_REDIRECT_OPS = new Set([">", ">>", ">|", "<>", "<", "<&"]);
const READ_ONLY_PIPE_FILTERS = new Set([
  "head",
  "tail",
  "sed",
  "cut",
  "sort",
  "uniq",
  "tr",
  "wc",
  "grep",
  "rg",
  "awk",
  "column",
  "cat",
  "nl",
]);

function formatShellEntry(entry: ParseEntry): string | undefined {
  if (typeof entry === "string") {
    return /[\s"'`\\$|&;<>()[\]*?~#]/.test(entry) ? quoteShell([entry]) : entry;
  }
  if ("op" in entry) {
    if (entry.op === "glob") return entry.pattern;
    return entry.op;
  }
  return undefined;
}

function isVisualEchoSeparator(tokens: readonly string[]): boolean {
  if (tokens[0] !== "echo" && tokens[0] !== "printf") return false;
  if (tokens.length < 2) return true;
  const body = tokens.slice(1).join(" ").trim();
  return /^[-=─━*#\s]+(?:[A-Za-z0-9 _:/-]+[-=─━*#\s]+)?$/.test(body) && body.includes("--");
}

// Strip benign stderr redirects (e.g. `2>/dev/null`, `2>&1`) and check whether
// any remaining redirect writes to a real file.
function stripBenignRedirects(entries: readonly ParseEntry[]): {
  tokens: string[];
  hasWriteOrComplexOp: boolean;
} {
  const tokens: string[] = [];
  let hasWriteOrComplexOp = false;

  for (let i = 0; i < entries.length; i++) {
    const entry = entries[i];
    if (typeof entry === "object" && "comment" in entry) continue;

    // Detect `2>/dev/null` or `2>&1` (shell-quote parses `2`, {op: ">"}, `/dev/null`
    // or `2`, {op: ">&"}, `1`).
    const nextEntry = entries[i + 1];
    if (entry === "2" && typeof nextEntry === "object" && nextEntry && "op" in nextEntry) {
      const op = nextEntry.op;
      const target = entries[i + 2];
      if ((op === ">&" && target === "1") || (op === ">" && target === "/dev/null")) {
        i += 2;
        continue;
      }
      if (op === ">" && target === "&" && entries[i + 3] === "1") {
        i += 3;
        continue;
      }
    }

    if (typeof entry === "string") {
      tokens.push(entry);
    } else if ("op" in entry) {
      if (entry.op === "glob") {
        tokens.push(entry.pattern);
      } else if (
        WRITE_REDIRECT_OPS.has(entry.op) ||
        entry.op === ">&" ||
        entry.op === "&" ||
        entry.op === "(" ||
        entry.op === ")"
      ) {
        hasWriteOrComplexOp = true;
      }
    }
  }

  return { tokens, hasWriteOrComplexOp };
}

export function parseShellSegments(cmd: string): ParsedShellSegment[] {
  const trimmed = cmd.trim();
  if (!trimmed) return [];

  const entries = parseShell(trimmed, (name) => `$${name}`);

  // Keep multiline scripts or control-flow blocks intact as a single Ran segment.
  const hasControlWord = entries.some((e) => typeof e === "string" && SHELL_CONTROL_WORDS.has(e));
  if (trimmed.includes("\n") || hasControlWord) {
    return [{ display: trimmed, primaryTokens: [], hasWriteOrComplexOp: true }];
  }

  const groups: ParseEntry[][] = [];
  let current: ParseEntry[] = [];
  let parenDepth = 0;

  for (const entry of entries) {
    if (typeof entry === "object" && "comment" in entry) continue;
    if (typeof entry === "object" && "op" in entry) {
      if (entry.op === "(") {
        parenDepth++;
        current.push(entry);
        continue;
      }
      if (entry.op === ")" && parenDepth > 0) {
        parenDepth--;
        current.push(entry);
        continue;
      }
      if (parenDepth === 0 && (entry.op === "&&" || entry.op === ";")) {
        if (current.length) {
          groups.push(current);
          current = [];
        }
        continue;
      }
    }
    current.push(entry);
  }
  if (current.length) groups.push(current);

  const parsed = groups.map((group) => {
    const displayParts: string[] = [];
    for (const entry of group) {
      const formatted = formatShellEntry(entry);
      if (formatted) displayParts.push(formatted);
    }

    // Drop trailing `|| echo ...` or `|| true` fallback when classifying primary stage,
    // unless the fallback itself performs redirects or writes.
    const orIdx = group.findIndex((e) => typeof e === "object" && "op" in e && e.op === "||");
    let mainGroup = group;
    let complexOr = false;
    if (orIdx >= 0) {
      const fallback = group.slice(orIdx + 1);
      const fbFirst = typeof fallback[0] === "string" ? fallback[0] : "";
      const fbRedirects = stripBenignRedirects(fallback);
      if (
        !fbRedirects.hasWriteOrComplexOp &&
        (fbFirst === "echo" || fbFirst === "printf" || fbFirst === "true" || fbFirst === ":")
      ) {
        mainGroup = group.slice(0, orIdx);
      } else {
        complexOr = true;
      }
    }

    // Split pipeline stages at `|`.
    const stages: ParseEntry[][] = [];
    let stage: ParseEntry[] = [];
    for (const entry of mainGroup) {
      if (typeof entry === "object" && "op" in entry && entry.op === "|") {
        stages.push(stage);
        stage = [];
      } else {
        stage.push(entry);
      }
    }
    if (stage.length) stages.push(stage);

    const primary = stripBenignRedirects(stages[0] ?? []);
    let hasWriteOrComplexOp = primary.hasWriteOrComplexOp || complexOr;
    for (let s = 1; s < stages.length; s++) {
      const pipeStage = stripBenignRedirects(stages[s]);
      const stageBin = pipeStage.tokens[0]?.split("/").at(-1) ?? "";
      if (pipeStage.hasWriteOrComplexOp || !READ_ONLY_PIPE_FILTERS.has(stageBin)) {
        hasWriteOrComplexOp = true;
        break;
      }
    }

    return {
      display: groups.length === 1 ? trimmed : displayParts.join(" "),
      primaryTokens: primary.tokens,
      hasWriteOrComplexOp,
    };
  });

  // Drop pure delimiter `echo ---` rows when accompanied by real commands so
  // consecutive inspection commands group cleanly like Codex.
  if (parsed.length > 1) {
    const filtered = parsed.filter(
      (seg) => seg.hasWriteOrComplexOp || !isVisualEchoSeparator(seg.primaryTokens),
    );
    if (filtered.length) return filtered;
  }
  return parsed;
}

function skillNameFromPath(path: string): string | undefined {
  const parts = path.split("/").filter(Boolean);
  if (parts.at(-1) !== "SKILL.md" || parts.length < 2) return undefined;
  const parent = parts.at(-2);
  return parent && parent !== "." ? parent : undefined;
}

function readsOrSkillValue(reads: Read[], running: boolean, workdir?: string): Value {
  const skillNames = reads.map((r) => skillNameFromPath(r.path));
  if (reads.length && skillNames.every(Boolean)) {
    return {
      kind: "reads",
      verb: "Skill",
      reads: reads.map((r, idx) => ({
        path: skillNames[idx]!,
        ...(r.ranges?.length ? { ranges: r.ranges } : {}),
        nonFile: true,
      })),
      workdir,
      running,
    };
  }
  return {
    kind: "reads",
    verb: "Read",
    reads,
    workdir,
    running,
  };
}

const RG_VALUED_FLAGS = new Set([
  "-g",
  "--glob",
  "--iglob",
  "-t",
  "--type",
  "-T",
  "--type-not",
  "--type-add",
  "-A",
  "--after-context",
  "-B",
  "--before-context",
  "-C",
  "--context",
  "-m",
  "--max-count",
  "--max-depth",
  "-E",
  "-r",
  "--color",
  "--colour",
  "--sort",
  "--sortr",
  "-j",
  "--threads",
  "-G",
  "--file-search-regex",
  "--ignore-dir",
  "--ignore-file",
  "--path-to-ignore",
]);

const FIND_MUTATING_FLAGS = new Set([
  "-delete",
  "-exec",
  "-execdir",
  "-ok",
  "-okdir",
  "-fprint",
  "-fprint0",
  "-fprintf",
  "-fls",
]);

const FIND_QUERY_FLAGS = new Set([
  "-name",
  "-iname",
  "-path",
  "-ipath",
  "-wholename",
  "-regex",
  "-iregex",
]);

const FIND_VALUED_FLAGS = new Set([
  "-type",
  "-maxdepth",
  "-mindepth",
  "-size",
  "-mtime",
  "-mmin",
  "-atime",
  "-amin",
  "-ctime",
  "-cmin",
  "-perm",
  "-user",
  "-group",
  "-newer",
  "-printf",
]);

const FD_VALUED_FLAGS = new Set([
  "-e",
  "--extension",
  "-t",
  "--type",
  "-E",
  "--exclude",
  "-d",
  "--max-depth",
  "--min-depth",
  "-c",
  "--color",
  "--search-path",
  "-S",
  "--size",
  "--changed-within",
  "--changed-before",
]);

export function classifyShellSegment(
  segment: ParsedShellSegment,
  running: boolean,
  workdir?: string,
): Value {
  const { display, primaryTokens: tokens, hasWriteOrComplexOp } = segment;
  const bin = tokens[0]?.split("/").at(-1) ?? "";

  if (!hasWriteOrComplexOp) {
    if (bin === "skills-mgr") {
      const sub = tokens[1];
      const target = tokens[2];
      if (sub === "get" && target && !target.startsWith("-")) {
        const range = tokens[3];
        const detail = range && !range.startsWith("-") ? `${target} ${range}` : target;
        return {
          kind: "reads",
          verb: "Skill",
          reads: [{ path: detail, nonFile: true }],
          workdir,
          running,
        };
      }
      if (sub === "run" && target && !target.startsWith("-")) {
        return {
          kind: "op",
          verb: "Skill",
          label: target,
          workdir,
          running,
        };
      }
    }

    if (bin === "mcat") {
      const reads: Read[] = [];
      let options = true;
      for (let i = 1; i < tokens.length; i++) {
        const tok = tokens[i];
        if (options && tok === "--") {
          options = false;
          continue;
        }
        if (options && (tok === "-n" || tok === "--max-tokens" || tok === "--lines")) {
          i++;
          continue;
        }
        if (options && tok.startsWith("-")) continue;
        const parsedRange =
          tok.includes(":") || tok.includes("-") ? parseCommandLineRange(tok) : undefined;
        if (parsedRange && reads.length) {
          const last = reads[reads.length - 1];
          const normalized = `${parsedRange.first}:${parsedRange.last}`;
          last.ranges = last.ranges ? [...last.ranges, normalized] : [normalized];
          continue;
        }
        reads.push({ path: tok });
      }
      if (reads.length) return readsOrSkillValue(reads, running, workdir);
    }

    if (bin === "cat" || bin === "head" || bin === "tail" || bin === "bat" || bin === "nl") {
      const files: Read[] = [];
      let options = true;
      for (let i = 1; i < tokens.length; i++) {
        const tok = tokens[i];
        if (options && tok === "--") {
          options = false;
          continue;
        }
        if (options && (tok === "-n" || tok === "-c" || tok === "--lines")) {
          i++;
          continue;
        }
        if (options && tok.startsWith("-")) continue;
        files.push({ path: tok });
      }
      if (files.length) return readsOrSkillValue(files, running, workdir);
    }

    if (bin === "sed" && tokens.length === 4 && tokens[1] === "-n" && !tokens[3].startsWith("-")) {
      const ranges: string[] = [];
      const parts = tokens[2]
        .split(";")
        .map((p) => p.trim())
        .filter(Boolean);
      const valid =
        parts.length > 0 &&
        parts.every((part) => {
          const match = /^([1-9]\d*)(?:,([1-9]\d*))?p$/.exec(part);
          if (!match) return false;
          const start = Number(match[1]);
          const end = match[2] ? Number(match[2]) : start;
          if (end < start) return false;
          ranges.push(match[2] ? `${start}:${end}` : String(start));
          return true;
        });
      if (valid) {
        return readsOrSkillValue([{ path: tokens[3], ranges }], running, workdir);
      }
    }

    if (bin === "mfinspect" || bin === "inspect_file") {
      const files: Read[] = [];
      let options = true;
      for (let i = 1; i < tokens.length; i++) {
        const tok = tokens[i];
        if (options && tok === "--") {
          options = false;
          continue;
        }
        if (options && tok === "--max-tokens") {
          i++;
          continue;
        }
        if (options && tok.startsWith("-")) continue;
        files.push({ path: tok });
      }
      if (files.length) {
        return {
          kind: "reads",
          verb: "Inspect",
          reads: files,
          workdir,
          running,
        };
      }
    }

    if (bin === "msymbol") {
      let idx = 1;
      if (tokens[idx] === "--workspace") idx += 2;
      if (tokens[idx] === "--") idx += 1;
      const mode = tokens[idx];
      const rest = tokens.slice(idx + 1);
      if (rest.length >= 2) {
        const subject = rest.join(" ");
        if (mode === "refs") {
          return {
            kind: "op",
            verb: "Search",
            search: { query: subject, targets: [] },
            workdir,
            running,
          };
        }
        if (mode === "def") {
          return {
            kind: "reads",
            verb: "Read",
            reads: [{ path: subject, nonFile: true }],
            workdir,
            running,
          };
        }
      }
    }

    if (
      bin === "command" &&
      tokens.length === 3 &&
      tokens[1] === "-v" &&
      !tokens[2].startsWith("-")
    ) {
      return {
        kind: "reads",
        verb: "Inspect",
        reads: [{ path: tokens[2], nonFile: true }],
        workdir,
        running,
      };
    }

    if (
      bin === "rg" ||
      bin === "rga" ||
      bin === "grep" ||
      bin === "egrep" ||
      bin === "fgrep" ||
      bin === "ag" ||
      bin === "ack"
    ) {
      let query: string | undefined;
      let listFiles = false;
      const targets: string[] = [];
      let options = true;
      for (let i = 1; i < tokens.length; i++) {
        const tok = tokens[i];
        if (options && tok === "--") {
          options = false;
          continue;
        }
        if (options && bin === "rg" && tok === "--files") {
          listFiles = true;
          continue;
        }
        if (options && (tok === "-e" || tok === "--regexp" || tok === "-f" || tok === "--file")) {
          const val = tokens[++i];
          if (val !== undefined && query === undefined) query = val;
          continue;
        }
        if (options && RG_VALUED_FLAGS.has(tok)) {
          i++;
          continue;
        }
        if (options && tok.startsWith("-")) continue;
        if (listFiles) {
          targets.push(tok);
        } else if (query === undefined) {
          query = tok;
        } else {
          targets.push(tok);
        }
      }
      if (listFiles) {
        return {
          kind: "reads",
          verb: "List",
          reads: (targets.length ? targets : ["."]).map((path) => ({ path })),
          workdir,
          running,
        };
      }
      if (query) {
        return {
          kind: "op",
          verb: "Search",
          search: { query, targets },
          workdir,
          running,
        };
      }
    }

    if (bin === "find" && tokens.length > 1) {
      const args = tokens.slice(1);
      if (!args.some((arg) => FIND_MUTATING_FLAGS.has(arg))) {
        const targets: string[] = [];
        let query: string | undefined;
        let sawPredicate = false;
        for (let i = 0; i < args.length; i++) {
          const arg = args[i];
          if (!sawPredicate && !arg.startsWith("-") && arg !== "!" && arg !== "(" && arg !== ")") {
            targets.push(arg);
            continue;
          }
          sawPredicate = true;
          if (FIND_QUERY_FLAGS.has(arg)) {
            const val = args[++i];
            if (val !== undefined && query === undefined) query = val;
            continue;
          }
          if (FIND_VALUED_FLAGS.has(arg)) {
            i++;
            continue;
          }
        }
        if (query) {
          return {
            kind: "op",
            verb: "Search",
            search: { query, targets },
            workdir,
            running,
          };
        }
        if (sawPredicate) {
          return {
            kind: "op",
            verb: "Search",
            search: { query: args.join(" "), targets: [] },
            workdir,
            running,
          };
        }
        return {
          kind: "reads",
          verb: "List",
          reads: (targets.length ? targets : ["."]).map((path) => ({ path })),
          workdir,
          running,
        };
      }
    }

    if (bin === "fd") {
      let query: string | undefined;
      const targets: string[] = [];
      let options = true;
      for (let i = 1; i < tokens.length; i++) {
        const tok = tokens[i];
        if (options && tok === "--") {
          options = false;
          continue;
        }
        if (options && FD_VALUED_FLAGS.has(tok)) {
          i++;
          continue;
        }
        if (options && tok.startsWith("-")) continue;
        if (query === undefined) query = tok;
        else targets.push(tok);
      }
      if (query) {
        return {
          kind: "op",
          verb: "Search",
          search: { query, targets },
          workdir,
          running,
        };
      }
      return {
        kind: "reads",
        verb: "List",
        reads: (targets.length ? targets : ["."]).map((path) => ({ path })),
        workdir,
        running,
      };
    }

    if (bin === "ls" || bin === "tree") {
      return {
        kind: "op",
        verb: "List",
        code: display,
        lang: "bash",
        workdir,
        running,
      };
    }

    if (bin === "git") {
      let subIdx = 1;
      while (subIdx < tokens.length && tokens[subIdx].startsWith("-")) {
        if (
          tokens[subIdx] === "-C" ||
          tokens[subIdx] === "-c" ||
          tokens[subIdx] === "--git-dir" ||
          tokens[subIdx] === "--work-tree"
        ) {
          subIdx += 2;
        } else {
          subIdx += 1;
        }
      }
      const sub = tokens[subIdx] ?? "";
      if (
        ["status", "log", "diff", "show", "rev-parse", "branch", "tag", "describe"].includes(sub)
      ) {
        return { kind: "op", verb: "Inspect", code: display, lang: "bash", workdir, running };
      }
      if (sub === "add") {
        return { kind: "op", verb: "Stage", code: display, lang: "bash", workdir, running };
      }
      if (sub === "commit") {
        return { kind: "op", verb: "Commit", code: display, lang: "bash", workdir, running };
      }
      if (sub === "ls-files") {
        return { kind: "op", verb: "List", code: display, lang: "bash", workdir, running };
      }
      if (sub === "grep") {
        const rest = tokens.slice(subIdx + 1).filter((t) => !t.startsWith("-"));
        if (rest.length) {
          return {
            kind: "op",
            verb: "Search",
            search: { query: rest[0], targets: rest.slice(1) },
            workdir,
            running,
          };
        }
      }
    }

    if (
      ["wc", "stat", "file", "du", "df", "pwd", "uname", "which", "strings", "ps", "ss"].includes(
        bin,
      )
    ) {
      return { kind: "op", verb: "Inspect", code: display, lang: "bash", workdir, running };
    }
  } else if (bin === "git") {
    let subIdx = 1;
    while (subIdx < tokens.length && tokens[subIdx].startsWith("-")) {
      if (tokens[subIdx] === "-C" || tokens[subIdx] === "-c") subIdx += 2;
      else subIdx += 1;
    }
    const sub = tokens[subIdx] ?? "";
    if (["status", "log", "diff", "show", "rev-parse", "branch"].includes(sub)) {
      return { kind: "op", verb: "Inspect", code: display, lang: "bash", workdir, running };
    }
  }

  return {
    kind: "op",
    verb: running ? "Running" : "Ran",
    code: display,
    lang: "bash",
    workdir,
    running,
  };
}

const QUIET_INSPECTION_VERBS = new Set(["Read", "Search", "List", "Inspect", "Skill"]);

export function isQuietInspectionVerb(verb?: string): boolean {
  return verb !== undefined && QUIET_INSPECTION_VERBS.has(verb);
}

const INSPECTION_OR_EDIT_VERBS = new Set([
  ...QUIET_INSPECTION_VERBS,
  "Edit",
  "Create",
  "Delete",
  "Move",
]);

interface CachedProjection {
  running: boolean;
  failed: boolean;
  diffs: readonly AcpDiffLike[];
  result: { entryKind: "tool" | "error"; values: Value[] };
}

const codeModeProjectionCache = new WeakMap<AcpCodeModeCell, CachedProjection>();

export function normalizeCodeModeOpPath(path: string): string {
  return path.replace(/^\.\//, "");
}

export function projectCodeModeValues(
  cell: AcpCodeModeCell,
  running: boolean,
  failed: boolean,
  diffs: readonly AcpDiffLike[],
): { entryKind: "tool" | "error"; values: Value[] } {
  const cached = codeModeProjectionCache.get(cell);
  if (cached && cached.running === running && cached.failed === failed && cached.diffs === diffs) {
    return cached.result;
  }
  const result = computeCodeModeValues(cell, running, failed, diffs);
  codeModeProjectionCache.set(cell, { running, failed, diffs, result });
  return result;
}

function computeCodeModeValues(
  cell: AcpCodeModeCell,
  running: boolean,
  failed: boolean,
  diffs: readonly AcpDiffLike[],
): { entryKind: "tool" | "error"; values: Value[] } {
  const combinedOut = [cell.stdout, cell.stderr].filter(Boolean).join("\n") || undefined;
  const formattedTail = formatCommandTail(combinedOut);

  if (cell.mode === "wait") {
    const tailFields = shouldShowInlineTail(formattedTail, false) ? formattedTail : {};
    return {
      entryKind: "tool",
      values: [
        {
          kind: "op",
          verb: "Wait",
          label: cell.cellId ? `cell ${cell.cellId}` : undefined,
          workdir: cell.workdir,
          duration: cell.durationMs,
          running,
          failed,
          exitCode: running || failed ? undefined : 0,
          ...tailFields,
        },
      ],
    };
  }

  if (cell.scriptFailed || failed) {
    const errLines = headLines(cell.errorText, 8) ?? [];
    const remaining = Math.max(0, 12 - errLines.length);
    const outLines = remaining > 0 ? (tailLines(combinedOut, remaining) ?? []) : [];
    const combinedTail = [...errLines, ...outLines];
    return {
      entryKind: "error",
      values: [
        {
          kind: "error",
          verb: "Error",
          label: "exec script failed",
          code: cell.code,
          lang: cell.code ? "javascript" : undefined,
          workdir: cell.workdir,
          duration: cell.durationMs,
          failed: true,
          tail: combinedTail.length ? combinedTail : undefined,
        },
      ],
    };
  }

  const code = cell.code ?? "";
  const { actions, hasDynamicExec, hasFigureHelp, hasFigureCall, hasTextSummary } = code
    ? analyzeCodeModeScript(code)
    : {
        actions: [],
        hasDynamicExec: false,
        hasFigureHelp: false,
        hasFigureCall: false,
        hasTextSummary: false,
      };

  // Pure figure.help() capability check matches Codex's "Checked visualization capabilities".
  if (hasFigureHelp && !actions.length && !hasDynamicExec && !hasFigureCall && !diffs.length) {
    return {
      entryKind: "tool",
      values: [
        {
          kind: "op",
          verb: "Checked",
          label: "visualization capabilities",
          code: cell.code,
          lang: cell.code ? "javascript" : undefined,
          duration: cell.durationMs,
          running,
          exitCode: running ? undefined : 0,
        },
      ],
    };
  }

  const opValues: Value[] = [];
  const editedPaths = new Set<string>();
  const mutatedPaths = new Set<string>();
  for (const action of actions) {
    if (action.kind !== "fs" || action.verb === "Read") continue;
    mutatedPaths.add(normalizeCodeModeOpPath(action.path));
    if (action.verb === "Move" && action.path.includes(" => ")) {
      for (const endpoint of action.path.split(" => ")) {
        if (endpoint) mutatedPaths.add(normalizeCodeModeOpPath(endpoint));
      }
    }
  }

  let lastEdit: { value: Value; normPath: string; count: number } | undefined;

  for (const action of actions) {
    if (action.kind === "fs") {
      if (action.verb === "Read") {
        const normPath = normalizeCodeModeOpPath(action.path);
        if (mutatedPaths.has(normPath)) continue;
        const prev = opValues.at(-1);
        if (
          prev?.kind === "reads" &&
          prev.verb === "Read" &&
          prev.reads &&
          prev.workdir === cell.workdir
        ) {
          if (!prev.reads.some((r) => normalizeCodeModeOpPath(r.path) === normPath)) {
            prev.reads.push({ path: action.path });
          }
        } else {
          lastEdit = undefined;
          opValues.push({
            kind: "reads",
            verb: "Read",
            reads: [{ path: action.path }],
            workdir: cell.workdir,
            running,
          });
        }
      } else {
        editedPaths.add(action.path);
        if (action.verb === "Move" && action.path.includes(" => ")) {
          for (const endpoint of action.path.split(" => ")) {
            if (endpoint) editedPaths.add(endpoint);
          }
        }
        const normPath = normalizeCodeModeOpPath(action.path);
        if (action.verb === "Edit" && lastEdit && lastEdit.normPath === normPath) {
          lastEdit.count += 1;
          lastEdit.value.label = `×${lastEdit.count}`;
          continue;
        }
        const value: Value = {
          kind: "op",
          verb: action.verb,
          path: action.path,
          workdir: cell.workdir,
          running,
        };
        opValues.push(value);
        lastEdit = action.verb === "Edit" ? { value, normPath, count: 1 } : undefined;
      }
    } else {
      lastEdit = undefined;
      const wd = action.workdir ?? cell.workdir;
      for (const seg of parseShellSegments(action.cmd)) {
        opValues.push(classifyShellSegment(seg, running, wd));
      }
    }
  }

  for (const diff of diffs) {
    if (editedPaths.has(diff.path)) continue;
    opValues.push({
      kind: "op",
      verb: "Edit",
      path: diff.path,
      code: diff.diff || undefined,
      lang: diff.diff ? "diff" : undefined,
      foldSource: diff.diff ? true : undefined,
      workdir: cell.workdir,
      running,
    });
  }

  if (opValues.length === 1 && !hasDynamicExec) {
    const only = opValues[0];
    const quiet = INSPECTION_OR_EDIT_VERBS.has(only.verb ?? "") || hasTextSummary;
    const tailFields = shouldShowInlineTail(formattedTail, quiet) ? formattedTail : {};
    return {
      entryKind: "tool",
      values: [
        {
          ...only,
          duration: cell.durationMs,
          exitCode: running ? undefined : 0,
          ...tailFields,
        },
      ],
    };
  }

  if (opValues.length > 1 && !hasDynamicExec) {
    const sharedWorkdir = opValues[0]?.workdir ?? cell.workdir;
    const allQuiet = opValues.every((v) => INSPECTION_OR_EDIT_VERBS.has(v.verb ?? ""));
    const tailFields = !allQuiet && shouldShowInlineTail(formattedTail, true) ? formattedTail : {};
    const stepValues = running
      ? opValues.map((v) => ({
          ...v,
          verb: v.verb === "Running" ? "Run" : v.verb,
          running: false,
          pending: true,
        }))
      : opValues;
    stepValues.push({
      kind: "op",
      verb: running ? "Running" : "Ran",
      workdir: sharedWorkdir,
      batchExit: true,
      running,
      exitCode: running ? undefined : 0,
      duration: cell.durationMs,
      ...tailFields,
    });
    return { entryKind: "tool", values: stepValues };
  }

  // Fallback for pure JavaScript cells (e.g. figure(), dynamic scripts).
  // Omit label (or use a "· " annotation) so ValueRow renders the syntax-highlighted
  // JS headline with a foldable "Script N lines" toggle, matching Codex's Run JavaScript.
  const jsTailFields = shouldShowInlineTail(formattedTail, hasTextSummary) ? formattedTail : {};
  return {
    entryKind: "tool",
    values: [
      {
        kind: "op",
        verb: "Run JavaScript",
        label: cell.box ? `· [${cell.box}]` : undefined,
        code: cell.code,
        lang: "javascript",
        workdir: cell.workdir,
        duration: cell.durationMs,
        running,
        failed,
        exitCode: running || failed ? undefined : 0,
        ...jsTailFields,
      },
    ],
  };
}

export function projectMcpToolValue(
  mcp: AcpMcpMeta,
  outputText: string | undefined,
  running: boolean,
  failed: boolean,
): Value {
  const hasArgs = mcp.args && Object.keys(mcp.args).length > 0;
  const formattedTail = formatCommandTail(outputText);
  const tailFields = failed || shouldShowInlineTail(formattedTail, true) ? formattedTail : {};
  return {
    kind: "op",
    verb: "Call",
    label: mcp.server ? `${mcp.server}:${mcp.tool}` : mcp.tool,
    code: hasArgs ? JSON.stringify(mcp.args, null, 2) : undefined,
    lang: hasArgs ? "json" : undefined,
    opaqueJSON: hasArgs ? true : undefined,
    running,
    failed,
    exitCode: running || failed ? undefined : 0,
    ...tailFields,
  };
}
