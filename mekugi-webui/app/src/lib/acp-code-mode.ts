import { parse as parseJs, type AnyNode as AstNode, type Program } from "acorn";
import { walk, type Node as WalkNode } from "estree-walker";
import {
  parse as parseBash,
  type Command,
  type CommandArgument,
  type Redirection,
  type WordPart,
} from "unbash";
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
  analysis?: AnalyzedScript;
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
  | { index: number; kind: "command"; cmd: string | string[]; workdir?: string }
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

function unwrapChain(node: AstNode | null | undefined): AstNode | undefined {
  if (!node) return undefined;
  return node.type === "ChainExpression" ? node.expression : node;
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
    if (prop.type === "Property" && propertyKey(prop) === name) {
      return prop.value;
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
  const raw = node.type === "TaggedTemplateExpression" && isMemberCall(node.tag, "String", "raw");
  const template = raw ? node.quasi : node;
  if (template?.type === "TemplateLiteral") {
    let out = "";
    for (let i = 0; i < template.quasis.length; i++) {
      const { value } = template.quasis[i];
      out += raw ? value.raw : (value.cooked ?? value.raw);
      if (i < template.expressions.length) {
        const part = evalStaticString(template.expressions[i], bindings);
        if (part === undefined) return undefined;
        out += part;
      }
    }
    return out;
  }
  if (node.type === "CallExpression") {
    const callee = unwrapChain(node.callee);
    if (
      callee?.type === "MemberExpression" &&
      memberKey(callee) === "join" &&
      callee.object.type === "ArrayExpression"
    ) {
      const sep = node.arguments.length === 0 ? "," : evalStaticString(node.arguments[0], bindings);
      if (sep !== undefined) {
        const parts = callee.object.elements.map((el) => evalStaticString(el, bindings));
        if (parts.every((part) => part !== undefined)) return parts.join(sep);
      }
    }
    if (isMemberCall(callee, "JSON", "stringify") && node.arguments.length >= 1) {
      const arg = node.arguments[0];
      const s = evalStaticString(arg, bindings);
      if (s !== undefined) return JSON.stringify(s);
      if (
        arg.type === "Literal" &&
        (typeof arg.value === "number" || typeof arg.value === "boolean" || arg.value === null)
      ) {
        return JSON.stringify(arg.value);
      }
    }
  }
  if (node.type === "BinaryExpression" && node.operator === "+") {
    const left = evalStaticString(node.left, bindings);
    const right = evalStaticString(node.right, bindings);
    if (left !== undefined && right !== undefined) return left + right;
  }
  return undefined;
}

function isExecWrapperFunction(fn: AstNode, paramName: string): boolean {
  let delegates = false;
  walk(fn as WalkNode, {
    enter(node) {
      const n = node as AstNode;
      if (n.type !== "CallExpression") return;
      if (!isMemberCall(n.callee, "tools", "exec_command")) return;
      const arg0 = n.arguments[0];
      if (!arg0 || arg0.type !== "ObjectExpression") return;
      const cmdVal = objectProperty(arg0, "cmd");
      if (cmdVal?.type === "Identifier" && cmdVal.name === paramName) {
        delegates = true;
      }
    },
  });
  return delegates;
}

// The Devbox transport prepends sandbox helpers after an optional @exec
// pragma. Omit that declaration only from the view, never the raw tool input.
function isDevboxPreamble(node: AstNode): boolean {
  if (
    node.type !== "VariableDeclaration" ||
    node.kind !== "const" ||
    node.declarations.length !== 1
  )
    return false;
  const { id, init } = node.declarations[0];
  if (
    id.type !== "Identifier" ||
    id.name !== "sbx" ||
    init?.type !== "CallExpression" ||
    !isMemberCall(init.callee, "Object", "freeze") ||
    init.arguments.length !== 1
  )
    return false;
  const obj = init.arguments[0];
  return (
    obj.type === "ObjectExpression" &&
    obj.properties.length > 0 &&
    obj.properties.every(
      (prop) =>
        prop.type === "Property" &&
        prop.value.type === "ArrowFunctionExpression" &&
        prop.value.body.type === "CallExpression" &&
        isMemberCall(prop.value.body.callee, "tools", "sbx_call"),
    )
  );
}

const stripMarker = (source: string) =>
  source.replace(/^(?:[ \t]*\/\/ mekugi-chat:[\da-f]{24}[ \t]*\r?\n)+/, "");

export function analyzeCodeModeScript(
  code: string | undefined,
  title: string,
): Pick<AcpCodeModeCell, "code" | "summary" | "analysis"> {
  if (!code) return { code, summary: title || "exec" };
  code = stripMarker(code);
  let program: Program;
  try {
    program = parseJs(code, {
      ecmaVersion: "latest",
      sourceType: "module",
      allowAwaitOutsideFunction: true,
      allowReturnOutsideFunction: true,
    });
  } catch {
    return { code, summary: code.trim().split("\n", 1)[0] || title || "exec" };
  }
  const first = program.body[0];
  const preamble = first && isDevboxPreamble(first) ? program.body.shift() : undefined;
  const body = program.body[0];
  const summary = (body ? code.slice(body.start).split("\n", 1)[0].trim() : "") || title || "exec";
  if (preamble)
    code = code.slice(0, preamble.start) + stripMarker(code.slice(preamble.end).trimStart());

  const bindings = new Map<string, string>();
  const wrapperNames = new Set<string>();
  const wrapperNodes = new Set<AstNode>();

  // Pass 1: collect top-level static string bindings and exec_command helper wrappers.
  walk(program as WalkNode, {
    enter(node) {
      const n = node as AstNode;
      if (n.type === "VariableDeclarator" && n.id.type === "Identifier" && n.init) {
        const init = n.init;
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
  walk(program as WalkNode, {
    enter(node) {
      const n = node as AstNode;
      if (wrapperNodes.has(n)) {
        this.skip();
        return;
      }
      if (
        n.type === "TaggedTemplateExpression" &&
        n.tag?.type === "Identifier" &&
        n.tag.name === "ui"
      ) {
        hasFigureCall = true;
        return;
      }
      if (n.type !== "CallExpression") return;

      const callee = unwrapChain(n.callee);
      if (!callee) return;
      const index = n.start;

      if (isMemberCall(callee, "ui", "help") || isMemberCall(callee, "figure", "help")) {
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
        const arg0 = n.arguments[0];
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
            const parts = argvProp.elements.map((el) => evalStaticString(el, bindings));
            if (parts.length && parts.every((part) => part !== undefined)) {
              actions.push({ index, kind: "command", cmd: parts, workdir });
              return;
            }
          }
        }
        hasDynamicExec = true;
        return;
      }

      if (callee.type === "Identifier" && wrapperNames.has(callee.name)) {
        const arg0 = n.arguments[0];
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
        const path = evalStaticString(n.arguments[0], bindings);
        if (path) actions.push({ index, kind: "fs", verb: "Read", path });
        return;
      }
      if (
        isMemberCall(callee, "fs", "writeFile") ||
        isMemberCall(callee, "utils", "replaceFile") ||
        isMemberCall(callee, "utils", "updateJson")
      ) {
        const path = evalStaticString(n.arguments[0], bindings);
        if (path) actions.push({ index, kind: "fs", verb: "Edit", path });
        return;
      }
      if (isMemberCall(callee, "fs", "copyFile")) {
        const dest = evalStaticString(n.arguments[1], bindings);
        if (dest) actions.push({ index, kind: "fs", verb: "Edit", path: dest });
        return;
      }
      if (isMemberCall(callee, "fs", "rm")) {
        const path = evalStaticString(n.arguments[0], bindings);
        if (path) actions.push({ index, kind: "fs", verb: "Delete", path });
        return;
      }
      if (isMemberCall(callee, "fs", "rename")) {
        const oldPath = evalStaticString(n.arguments[0], bindings);
        const newPath = evalStaticString(n.arguments[1], bindings);
        if (oldPath && newPath) {
          actions.push({ index, kind: "fs", verb: "Move", path: `${oldPath} => ${newPath}` });
        }
      }
    },
  });

  actions.sort((a, b) => a.index - b.index);
  return {
    code,
    summary,
    analysis: { actions, hasDynamicExec, hasFigureHelp, hasFigureCall, hasTextSummary },
  };
}

interface ShellStep {
  display: string;
  argv?: string[];
  standalone?: boolean;
}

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

function literalPart(part: WordPart): boolean {
  return (
    part.type === "Literal" ||
    part.type === "SingleQuoted" ||
    part.type === "AnsiCQuoted" ||
    (part.type === "DoubleQuoted" && part.parts.every((child) => child.type === "Literal"))
  );
}

function literalWord(arg: CommandArgument): boolean {
  return arg.type === "Word" && (!arg.parts || arg.parts.every(literalPart));
}

function quietStderr(r: Redirection): boolean {
  return (
    r.type === "Redirect" &&
    r.descriptor?.type === "FileDescriptor" &&
    r.descriptor.value === 2 &&
    !!r.target &&
    literalWord(r.target) &&
    ((r.operator === ">" && r.target.value === "/dev/null") ||
      (r.operator === ">&" && r.target.value === "1"))
  );
}

// Patterns can describe read targets, but never prove a print is decorative.
function displayPart(part: WordPart): boolean {
  return (
    literalPart(part) ||
    ((part.type === "Glob" || part.type === "BraceExpansion") &&
      (!part.parts || part.parts.every(literalPart)))
  );
}

function displayArgv(command: Command): string[] | undefined {
  const { name, prefix, redirects } = command;
  if (!name || !literalWord(name) || prefix.length || !redirects.every(quietStderr)) return;
  const argv = [name.value];
  for (const arg of command.args) {
    if (arg.type !== "Word" || (arg.parts && !arg.parts.every(displayPart))) return;
    argv.push(arg.value);
  }
  return argv;
}

// Only top-level commands are activity steps. Never walk into substitutions,
// heredocs, loops or branches and present their contents as separate actions.
function shellSteps(script: string): ShellStep[] | undefined {
  const ast = parseBash(script);
  if (ast.errors?.length) return;

  const steps: ShellStep[] = [];
  for (const { command, background } of ast.commands) {
    if (background) return;
    const list = command.type === "AndOr" ? command.commands : [command];
    for (const [i, node] of list.entries()) {
      const stages = node.type === "Pipeline" ? node.commands : [node];
      // HereDoc bodies extend beyond the AST command's source range.
      if (
        !stages.every(
          (c): c is Command =>
            c.type === "Command" && !c.redirects.some((r) => r.type === "HereDoc"),
        )
      )
        return;
      const [primary, ...filters] = stages.map(displayArgv);
      const standalone =
        node.type === "Command" && !node.redirects.length && node.args.every(literalWord);
      if (command.type === "AndOr" && command.operators[i - 1] === "||") {
        if (!standalone || primary?.length !== 1 || !["true", ":"].includes(primary[0])) return;
        continue;
      }
      const transparent =
        node.type !== "Pipeline" ||
        (!node.prefixes.length &&
          node.operators.every((op) => op === "|") &&
          filters.every((args) => args && READ_ONLY_PIPE_FILTERS.has(args[0].split("/").at(-1)!)));
      steps.push({
        display: script.slice(node.pos, node.end),
        argv: transparent ? primary : undefined,
        standalone,
      });
    }
  }
  return steps;
}

function headingTitle(words: string[]): boolean {
  return /^[A-Z]/.test(words[0]) && words.every((word) => /^[A-Za-z][A-Za-z/-]*$/.test(word));
}

// Match the native command_display heading policy on literal argv only.
// No shell syntax is inferred from rendered command text.
function decorativePrint({ argv, standalone }: ShellStep, next?: ShellStep): boolean {
  if (!standalone || !argv) return false;
  const bin = argv[0].split("/").at(-1);
  const args = argv.slice(1);
  let text: string;
  if (bin === "echo") {
    let i = 0;
    while (/^-[enE]+$/.test(args[i])) i++;
    if (args[i] === "--") i++;
    text = args.slice(i).join(" ");
  } else if (bin === "printf" && args.length === 1 && !args[0].includes("%")) {
    text = args[0];
  } else if (
    bin === "printf" &&
    args.length === 2 &&
    (args[0] === "%s\\n" || args[0] === "\\n%s\\n")
  ) {
    text = args[1];
  } else return false;

  const label = text.replaceAll("\\n", "\n").trim();
  if (!label || label.includes("\n") || label.includes("\r") || label.includes("\\")) return false;
  if (["---", "===", "###"].some((s) => label.startsWith(s) && label.endsWith(s))) return true;
  if (label.length > 1 && label.endsWith(":")) return true;
  if (bin === "printf" && (args.length !== 1 || !text.endsWith("\\n"))) return false;

  const words = label.split(" ");
  for (const suffix of [" checks passed.", " evidence remains available."]) {
    if (label.endsWith(suffix) && headingTitle(label.slice(0, -suffix.length).split(" ")))
      return true;
  }
  if (
    text.startsWith("\\n") &&
    text.endsWith("\\n") &&
    (words.length === 1 ? /^[A-Z][A-Z/-]+$/.test(label) : headingTitle(words))
  )
    return true;
  const following = next?.argv?.[0].split("/").at(-1);
  return (
    !!following &&
    !["echo", "printf", "mrun"].includes(following) &&
    words.length > 1 &&
    /[A-Za-z]/.test(label) &&
    words.every((word) => /^[A-Za-z0-9][A-Za-z0-9/-]*$/.test(word))
  );
}

export function classifyShellCommand(
  cmd: string | string[],
  running: boolean,
  workdir?: string,
): Value[] {
  // exec_command's argv form is already tokenized. Never reinterpret arguments as shell syntax.
  if (Array.isArray(cmd))
    return [classifyShellSegment({ display: cmd.join(" "), argv: cmd }, running, workdir)];
  const script = cmd.trim();
  if (!script) return [];
  const steps = shellSteps(script);
  if (!steps?.length) return [classifyShellSegment({ display: script }, running, workdir)];
  const visible = steps.filter((step, i) => !decorativePrint(step, steps[i + 1]));
  return (visible.length ? visible : steps).map((step) =>
    classifyShellSegment(step, running, workdir),
  );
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

function classifyShellSegment(
  { display, argv: tokens }: ShellStep,
  running: boolean,
  workdir?: string,
): Value {
  if (tokens) {
    const bin = tokens[0].split("/").at(-1) ?? "";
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
        if (
          options &&
          (bin === "head" || bin === "tail") &&
          ["-n", "-c", "--lines", "--bytes"].includes(tok)
        ) {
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
          label: cell.cellId ? `cell ${cell.cellId}` : "Wait",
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

  const {
    actions = [],
    hasDynamicExec,
    hasFigureHelp,
    hasFigureCall,
    hasTextSummary = false,
  } = cell.analysis ?? {};

  // Pure ui.help() (or a historical figure.help()) capability check matches Codex's "Checked visualization capabilities".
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
      for (const value of classifyShellCommand(
        action.cmd,
        running,
        action.workdir ?? cell.workdir,
      )) {
        opValues.push(value);
      }
    }
  }

  // Attached diffs are evidence, not additional commands. Keep the result
  // with the single command even when its one-line summary starts folded.
  const singleCommand =
    actions.length === 1 && actions[0].kind === "command" && opValues.length === 1;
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

  if ((singleCommand || opValues.length === 1) && !hasDynamicExec) {
    const only = opValues[0];
    const quiet = INSPECTION_OR_EDIT_VERBS.has(only.verb ?? "");
    const tailFields = shouldShowInlineTail(formattedTail, quiet || hasTextSummary)
      ? formattedTail
      : singleCommand && !quiet && formattedTail.tail?.length
        ? { ...formattedTail, foldOutput: true }
        : {};
    return {
      entryKind: "tool",
      values: [
        {
          ...only,
          duration: cell.durationMs,
          exitCode: running ? undefined : 0,
          ...tailFields,
        },
        ...opValues.slice(1),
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

  if (!cell.code?.trim()) {
    const tailFields = shouldShowInlineTail(formattedTail, false) ? formattedTail : {};
    return {
      entryKind: "tool",
      values: [
        {
          kind: "op",
          verb: running ? "Running" : "Ran",
          label: [
            cell.box || "Devbox",
            running ? "Waiting for command details" : "Command unavailable",
          ].join(" · "),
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

  // Fallback for pure JavaScript cells (e.g. UI templates, dynamic scripts).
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
