import { parseDetailLink } from "./detail-link";
import { markdownMath } from "./math";
import MarkdownIt, { type Env, type Token } from "markdown-it";

export const markdownImages = Symbol("markdownImages");
export type MarkdownImages = Pick<import("./stream.svelte").Stream, "markdownImage">;

// Recorded text is untrusted. Local links use the machine's shared file
// interaction instead of navigating the browser filesystem.
const encoder = new TextEncoder();
const decoder = new TextDecoder();

const web = /^(?:https?:\/\/|mailto:)/i;
const runPrefix = "mekugi:run/";
const local = (href: string) =>
  !/^[#?]/.test(href) &&
  (!/^[a-z][a-z\d+.-]*:/i.test(href) || href.startsWith("/") || href.startsWith("file:"));

// File-shaped operands, as the terminal's rawFilePath recognizes them without
// touching the filesystem. Like the terminal, the transcript links one only
// after the workspace confirms a regular file, so `self.inner` or "e.g." stay text.
export function fileCandidate(candidate: string): boolean {
  if (candidate.startsWith("file:/")) return parseDetailLink(candidate)?.kind === "file";
  const path = candidate.replace(/^@/, "");
  if (
    !path ||
    /^[#!@$?]/.test(path) ||
    /["'(){}[\]=*;]/.test(path) ||
    ["\0", "\r", "\n", "\x1b"].some((control) => path.includes(control)) ||
    path.includes("://")
  )
    return false;
  const colon = path.lastIndexOf(":");
  const base = colon >= 0 ? path.slice(0, colon) : path;
  const name = base.slice(base.lastIndexOf("/") + 1);
  const file = name.includes(".") && name.replace(/^[. ]+|[. ]+$/g, "") !== "";
  if (base.startsWith("/")) {
    // A workspace file is never a root entry, so "/b" from "</b>" stays text.
    const [first, ...rest] = base.slice(1).split("/");
    return (
      name !== "" && rest.length > 0 && !/^[+-]?\d+$/.test(first) && (first !== "root" || file)
    );
  }
  const first = base.split("/")[0];
  return !base.includes(":") && !/[ \t]/.test(first) && name !== "" && (base.includes("/") || file);
}

const barePath = /(^|[ \t<(["'])([^ \t<>[\](){}"'`*]+)/g;

function addTokenClass(token: Token, name: string) {
  const existing = String(token.attrGet("class") ?? "");
  if (!existing) token.attrSet("class", name);
  else if (!existing.split(/\s+/).includes(name)) token.attrSet("class", `${existing} ${name}`);
}

function createMarkdown(breaks: boolean) {
  const instance = new MarkdownIt({ html: false, linkify: true, breaks });
  const validateLink = instance.validateLink.bind(instance);
  instance.validateLink = (href) => href.startsWith("file:") || validateLink(href);
  const defaultLinkOpen =
    instance.renderer.rules.link_open ??
    ((tokens, i, options, _env, self) => self.renderToken(tokens, i, options));

  // GFM task lists: turn leading "[ ] " / "[x] " / "[X] " in list item
  // paragraphs into read-only checkboxes without pulling in a third-party plugin.
  instance.core.ruler.push("task_lists", (state) => {
    const tokens = state.tokens;

    for (let i = 2; i < tokens.length; i++) {
      const inlineToken = tokens[i];
      if (
        inlineToken.type !== "inline" ||
        !inlineToken.children?.length ||
        tokens[i - 1].type !== "paragraph_open" ||
        tokens[i - 2].type !== "list_item_open"
      )
        continue;
      const first = inlineToken.children[0];
      if (first.type !== "text") continue;
      const spaced = /^\[([ xX])\][ \t]+/.exec(first.content);
      const exact = !spaced && /^\[([ xX])\]$/.exec(first.content);
      const trailingBreak =
        inlineToken.children.length === 1 ||
        inlineToken.children[1].type === "softbreak" ||
        inlineToken.children[1].type === "hardbreak";
      const match = spaced || (exact && trailingBreak ? exact : null);
      if (!match) continue;

      const checked = match[1] !== " ";
      const rest = first.content.slice(match[0].length);
      const checkbox = new state.Token("task_list_checkbox", "input", 0);
      checkbox.meta = { checked };
      if (rest) {
        first.content = rest;
        inlineToken.children.unshift(checkbox);
      } else {
        inlineToken.children[0] = checkbox;
      }

      const item = tokens[i - 2];
      addTokenClass(item, "task-list-item");
      for (let j = i - 3; j >= 0; j--) {
        if (
          tokens[j].level === item.level - 1 &&
          (tokens[j].type === "bullet_list_open" || tokens[j].type === "ordered_list_open")
        ) {
          addTokenClass(tokens[j], "contains-task-list");
          break;
        }
      }
    }
  });
  instance.renderer.rules.task_list_checkbox = (tokens, i) =>
    tokens[i].meta?.checked
      ? '<input class="task-list-item-checkbox" type="checkbox" checked disabled>'
      : '<input class="task-list-item-checkbox" type="checkbox" disabled>';

  // Code spans and bare prose naming a file become candidates; Markdown.svelte
  // links those the workspace confirms.
  instance.core.ruler.push("file_candidates", (state) => {
    // Local view expressions may include the reader's input. Never turn
    // them into image requests, file lookups or actionable links.
    if (state.env?.localOnly) {
      for (const token of state.tokens) {
        for (const child of token.children ?? []) {
          if (["image", "link_open", "link_close"].includes(child.type)) {
            child.type = "text";
            child.attrs = [];
          }
        }
      }
      return;
    }
    if (state.env?.plainOperands) return;
    const candidate = (path: string, inner: Token[]) => {
      const open = new state.Token("file_candidate_open", "span", 1);
      open.meta = { path };
      return [open, ...inner, new state.Token("file_candidate_close", "span", -1)];
    };
    const text = (content: string) => Object.assign(new state.Token("text", "", 0), { content });
    for (const block of state.tokens) {
      if (block.type !== "inline" || !block.children) continue;
      let depth = 0;
      block.children = block.children.flatMap((child) => {
        if (child.type === "link_open") depth++;
        if (child.type === "link_close") depth--;
        if (depth > 0) return [child];
        if (child.type === "code_inline")
          return fileCandidate(child.content) ? candidate(child.content, [child]) : [child];
        if (child.type !== "text") return [child];
        const out: Token[] = [];
        let at = 0;
        for (const match of child.content.matchAll(barePath)) {
          const path = match[2].replace(/[.,;!?]+$/, "");
          if (!fileCandidate(path)) continue;
          const start = match.index + match[1].length;
          if (start > at) out.push(text(child.content.slice(at, start)));
          out.push(...candidate(path, [text(path)]));
          at = start + path.length;
        }
        if (!out.length) return [child];
        if (at < child.content.length) out.push(text(child.content.slice(at)));
        return out;
      });
    }
  });
  instance.renderer.rules.file_candidate_open = (tokens, i) =>
    `<span class="file-candidate" data-file-candidate="${instance.utils.escapeHtml(String(tokens[i].meta?.path))}">`;
  instance.renderer.rules.file_candidate_close = () => "</span>";

  instance.renderer.rules.link_open = (tokens, i, options, env, self) => {
    const href = String(tokens[i].attrGet("href") ?? "");
    if (href.startsWith(runPrefix)) {
      tokens[i].attrSet("href", "#activity-details");
      tokens[i].attrSet("class", "file-link");
      tokens[i].attrSet("data-run-link", href);
      tokens[i].attrSet("title", href);
      return defaultLinkOpen(tokens, i, options, env, self);
    }
    if (!web.test(href)) {
      tokens[i].attrs = [];
      tokens[i].tag = local(href) ? "a" : "span";
      if (local(href)) {
        tokens[i].attrSet("href", "#activity-details");
        let path = href;
        if (!href.startsWith("file:")) {
          try {
            path = decodeURIComponent(href);
          } catch {
            /* Preserve a literal malformed escape. */
          }
        }
        tokens[i].attrSet("data-file-link", path);
        if (/\.(?:png|jpe?g|gif|webp)$/i.test(href) && parseDetailLink(path)?.kind === "file")
          tokens[i].attrSet("data-image-preview", href);
      }
      tokens[i].attrSet("class", "file-link");
      tokens[i].attrSet("title", href);
      const close = tokens.slice(i + 1).find((t) => t.type === "link_close");
      if (close) close.tag = tokens[i].tag;
      return self.renderToken(tokens, i, options);
    }
    tokens[i].attrSet("target", "_blank");
    tokens[i].attrSet("rel", "noopener noreferrer");
    return defaultLinkOpen(tokens, i, options, env, self);
  };

  // Keep the table's native column sizing. Only its wrapper scrolls on narrow panes.
  instance.renderer.rules.table_open = () => '<div class="table-scroll"><table>\n';
  instance.renderer.rules.table_close = () => "</table></div>\n";

  // Leave the URL inert. Markdown.svelte requests validated bytes from the
  // current machine, never directly from a host named by transcript text.
  instance.renderer.rules.image = (tokens, i) => {
    const src = String(tokens[i].attrGet("src") ?? "");
    const alt = instance.utils.escapeHtml(tokens[i].content || src);
    if (!src || (!local(src) && !/^https?:\/\//i.test(src))) return alt;
    return `<span data-markdown-image="${instance.utils.escapeHtml(src)}" data-alt="${alt}">${alt}</span>`;
  };

  return instance;
}

const md = createMarkdown(false);
const mdBreaks = createMarkdown(true);
markdownMath(md);
markdownMath(mdBreaks);
const mdUser = createMarkdown(false);
// An unmarked line after a user quote belongs to the user's own message.
mdUser.block.ruler.before(
  "paragraph",
  "end_explicit_quote",
  (_state, _start, _end, silent) => silent,
  {
    alt: ["blockquote"],
  },
);

// An unterminated Markdown fence can contain an example of a reply frame.
export function endsInFence(text: string): boolean {
  return md.parse(text, {}).at(-1)?.type === "fence";
}

type AnswerPart = { text: string } | { view: string };
type AssistantBlocksResult = { parts: AnswerPart[]; context: Env };

type AssistantBlocksState = {
  prefix: string;
  parts: AnswerPart[];
  views: number;
  base: Env | undefined;
  refs: NonNullable<Env["references"]>;
};

function mergeReferences(base: Env | undefined, refs: NonNullable<Env["references"]>): Env {
  const baseRefs =
    base && typeof base.references === "object" && base.references ? base.references : {};
  return { ...base, references: { ...baseRefs, ...refs } };
}

function parseAssistantBlocks(
  text: string,
  context: Env | undefined,
  state?: AssistantBlocksState,
): AssistantBlocksResult | undefined {
  if (!text.includes("mekugi-view")) {
    if (state) {
      state.prefix = "";
      state.parts = [];
      state.views = 0;
      state.base = context;
      state.refs = {};
    }
    return;
  }
  const source = text.replace(/\r\n?/g, "\n");
  const reusable = Boolean(
    state && state.prefix && state.base === context && source.startsWith(state.prefix),
  );
  const baseParts = reusable ? state!.parts : [];
  let count = reusable ? state!.views : 0;
  const parseEnv = reusable
    ? mergeReferences(context, state!.refs)
    : context
      ? {
          ...context,
          ...(context.references ? { references: { ...context.references } } : {}),
        }
      : {};
  const tail = reusable ? source.slice(state!.prefix.length) : source;
  if (!tail) {
    return baseParts.length ? { parts: baseParts, context: parseEnv } : undefined;
  }

  // Find fences and link definitions without re-running inline parsing,
  // linkification or file discovery on every streamed fragment.
  const tokens: Token[] = [];
  md.block.parse(tail, md, parseEnv, tokens);
  const lines = tail.split("\n");
  const added: AnswerPart[] = [];
  let start = 0;
  let sealedLines = 0;
  let sealedCount = count;
  let sealedLen = 0;
  function prose(end: number) {
    const part = lines.slice(start, end).join("\n");
    if (part.trim()) added.push({ text: part });
  }
  if (count < 8) {
    for (const token of tokens) {
      if (
        token.type !== "fence" ||
        token.level ||
        token.info.trim() !== "mekugi-view" ||
        token.markup !== "```" ||
        !token.map
      )
        continue;
      const [first, end] = token.map;
      if (!/^ {0,3}`{3,}[ \t]*$/.test(lines[end - 1])) continue;
      prose(first);
      added.push({ view: token.content.trim() });
      start = end;
      count++;
      // Only seal past a closing fence once a newline follows it, so trailing
      // characters appended to an EOF fence line still re-evaluate cleanly.
      if (end < lines.length) {
        sealedLines = end;
        sealedCount = count;
        sealedLen = added.length;
      }
      if (count === 8) break;
    }
  }
  if (!baseParts.length && !added.length) {
    if (state) {
      state.prefix = "";
      state.parts = [];
      state.views = 0;
      state.base = context;
      state.refs = {};
    }
    return;
  }
  if (state) {
    if (sealedLines > 0) {
      const sealedSlice = lines.slice(0, sealedLines).join("\n") + "\n";
      const nextPrefix = (reusable ? state.prefix : "") + sealedSlice;
      const prefixEnv = reusable
        ? mergeReferences(context, state.refs)
        : context
          ? {
              ...context,
              ...(context.references ? { references: { ...context.references } } : {}),
            }
          : {};
      // Record reference definitions that belong strictly to the sealed prefix
      // so later replacements or trailing ref edits stay accurate.
      const prefixTokens: Token[] = [];
      md.block.parse(sealedSlice, md, prefixEnv, prefixTokens);
      state.prefix = nextPrefix;
      state.parts = [...baseParts, ...added.slice(0, sealedLen)];
      state.views = sealedCount;
      state.base = context;
      state.refs =
        prefixEnv.references && typeof prefixEnv.references === "object"
          ? { ...prefixEnv.references }
          : {};
    } else if (!reusable) {
      state.prefix = "";
      state.parts = [];
      state.views = 0;
      state.base = context;
      state.refs = {};
    }
  }
  prose(lines.length);
  const parts = baseParts.length ? [...baseParts, ...added] : added;
  return { parts, context: parseEnv };
}

export function createAssistantBlocksParser() {
  const state: AssistantBlocksState = {
    prefix: "",
    parts: [],
    views: 0,
    base: undefined,
    refs: {},
  };
  return (text: string, context?: Env) => parseAssistantBlocks(text, context, state);
}

// Use the document parser's actual block boundaries. Examples inside
// longer fences, quotes, and lists stay Markdown. A partial fence isn't
// a committed view, even if its body already looks like complete JSON.
export function assistantBlocks(text: string, context?: Env) {
  return parseAssistantBlocks(text, context);
}

// Sections share their original document's link definitions.
export function referenceContext(text: string): Env {
  const context = {};
  md.parse(text, context);
  return context;
}

const maxRenderCacheEntries = 512;
const maxCachedInputChars = 65_536;
const blockCache = new Map<string, string>();
const inlineCache = new Map<string, string>();
const toolLabelCache = new Map<string, string>();

function cachedRender(cache: Map<string, string>, key: string, render: () => string): string {
  if (key.length > maxCachedInputChars) return render();
  const hit = cache.get(key);
  if (hit !== undefined) {
    cache.delete(key);
    cache.set(key, hit);
    return hit;
  }
  const value = render();
  cache.set(key, value);
  if (cache.size > maxRenderCacheEntries) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  return value;
}

export const block = (text: string, context?: Env, breaks = false, streaming = false) =>
  context || streaming
    ? (breaks ? mdBreaks : md).render(text, {
        ...context,
        math: true,
        mathTail: streaming ? text.trimEnd() : undefined,
      })
    : cachedRender(blockCache, (breaks ? "1:" : "0:") + text, () =>
        (breaks ? mdBreaks : md).render(text, { math: true }),
      );
export const inline = (text: string, context?: Env) =>
  context
    ? md.renderInline(text, context)
    : cachedRender(inlineCache, text, () => md.renderInline(text));
export const literal = (text: string) => md.utils.escapeHtml(text);

const plainBlockTokens = new Set(["paragraph_open", "inline", "paragraph_close", "code_block"]);
const plainInlineTokens = new Set(["text", "softbreak", "hardbreak"]);
const backslashHardbreak = /(?:^|[^\\])(?:\\\\)*\\\r?\n/;

// True when text contains Markdown syntax (fences, lists, headings, tables,
// backslash hard breaks, emphasis, links, or inline code) rather than an
// aligned or right-padded plain-text mockup.
export function isMarkdownPreview(text: string): boolean {
  const tokens = md.parse(text, { plainOperands: true });
  const hasBackslashBreak = backslashHardbreak.test(text);
  for (const token of tokens) {
    if (!plainBlockTokens.has(token.type)) return true;
    if (token.type !== "inline" || !token.children) continue;
    for (const child of token.children) {
      if (!plainInlineTokens.has(child.type)) return true;
      if (child.type === "hardbreak" && hasBackslashBreak) return true;
    }
  }
  return false;
}

// True when text contains block-level Markdown (fences, lists, quotes,
// headings, tables, multiple paragraphs, or line breaks with visible block
// output) that should render as block Markdown rather than inline.
export function hasBlockMarkdown(text: string, context?: Env): boolean {
  const tokens = md.parse(text, context ? { ...context } : {});
  if (tokens.length === 0) return false;
  let paragraphs = 0;
  for (const token of tokens) {
    if (token.type === "paragraph_open") {
      paragraphs++;
      if (paragraphs > 1) return true;
    } else if (token.type !== "inline" && token.type !== "paragraph_close") {
      return true;
    }
  }
  return text.includes("\n");
}

// Classified labels already quote operands as Markdown code spans. Keep their
// boundaries rather than splitting punctuation inside commands or search patterns.
export function toolLabel(text: string, verb: string): string {
  return cachedRender(toolLabelCache, verb + "\0" + text, () => {
    // The label sits inside its row's own control, so operands are not links.
    const tokens = md.parseInline(text, { plainOperands: true });
    for (const token of tokens) {
      const children = token.children ?? [];
      let operand = 0;
      for (let i = 0; i < children.length; i++) {
        const child = children[i];
        if (child.type === "code_inline") {
          child.attrSet(
            "class",
            verb === "Search" && operand === 0 ? "text-accent" : "tool-operand",
          );
          operand++;
        } else if (
          child.type === "text" &&
          child.content === ", " &&
          children[i - 1]?.type === "code_inline" &&
          children[i + 1]?.type === "code_inline"
        )
          child.content = " ";
      }
    }
    return md.renderer.render(tokens, md.options, {});
  });
}

// Only published byte spans are markers. Identical unbound text stays ordinary.
export function userBlock(text: string, spans?: import("./protocol").Entry["spans"]): string {
  if (!spans?.length) return mdUser.render(text);
  const bytes = encoder.encode(text);
  let prefix = "[mekugi-bound:";
  while (text.includes(prefix)) prefix += ":";
  const markers: { key: string; html: string }[] = [];
  const colours = ["text-marker-image", "text-positive", "text-kind-write", "text-accent"];
  let at = 0,
    source = "";
  for (const span of spans) {
    if (
      span.Start < at ||
      span.End <= span.Start ||
      span.End > bytes.length ||
      (bytes[span.Start] & 0xc0) === 0x80 ||
      (span.End < bytes.length && (bytes[span.End] & 0xc0) === 0x80)
    )
      continue;
    const colour = colours[span.Kind];
    if (!colour) continue;
    const key = `${prefix}${markers.length}]`;
    markers.push({
      key,
      html: `<span class="font-semibold wrap-anywhere ${colour}">${md.utils.escapeHtml(decoder.decode(bytes.slice(span.Start, span.End)))}</span>`,
    });
    source += decoder.decode(bytes.slice(at, span.Start)) + key;
    at = span.End;
  }
  source += decoder.decode(bytes.slice(at));
  return mdUser
    .render(source)
    .split(/(<[^>]*>)/)
    .map((part, i) => {
      if (i % 2) return part;
      for (const marker of markers) part = part.replaceAll(marker.key, marker.html);
      return part;
    })
    .join("");
}
