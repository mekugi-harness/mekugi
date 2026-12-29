import MarkdownIt from "markdown-it";
import {
  baseKeymap,
  chainCommands,
  exitCode,
  liftEmptyBlock,
  setBlockType,
  splitBlock,
  toggleMark,
  wrapIn,
} from "prosemirror-commands";
import { closeHistory, history, redo, undo } from "prosemirror-history";
import {
  InputRule,
  inputRules,
  textblockTypeInputRule,
  wrappingInputRule,
} from "prosemirror-inputrules";
import { keymap } from "prosemirror-keymap";
import { MarkdownParser } from "prosemirror-markdown";
import {
  Fragment,
  Mark,
  Schema,
  Slice,
  type MarkType,
  type Node as PMNode,
  type NodeSpec,
  type MarkSpec,
} from "prosemirror-model";
import { liftListItem, sinkListItem, splitListItem, wrapInList } from "prosemirror-schema-list";
import { EditorState, Plugin, TextSelection, type Command } from "prosemirror-state";
import { Decoration, DecorationSet, type EditorView } from "prosemirror-view";
import {
  attachmentPlaceholder,
  imageAttachment,
  labelAttachment,
  type PendingAttachment,
} from "./attachments";
import { newIdentity } from "./transport";

function isImage(item: PendingAttachment) {
  return "path" in item
    ? !item.fileReference
    : item.reference === undefined && imageAttachment(item);
}

function placeholderColour(item: PendingAttachment, label: string): string {
  if (("file" in item && item.reference !== undefined) || label.startsWith("[Selected "))
    return "text-kind-write";
  if (isImage(item) || label.startsWith("[Image ")) return "text-marker-image";
  return "text-positive";
}

const nodes: Record<string, NodeSpec> = {
  doc: { content: "block+" },
  paragraph: {
    content: "inline*",
    group: "block",
    parseDOM: [{ tag: "p" }],
    toDOM: () => ["p", 0],
  },
  blockquote: {
    content: "block+",
    group: "block",
    defining: true,
    parseDOM: [{ tag: "blockquote" }],
    toDOM: () => ["blockquote", 0],
  },
  horizontal_rule: {
    group: "block",
    parseDOM: [{ tag: "hr" }],
    toDOM: () => ["hr"],
  },
  heading: {
    attrs: { level: { default: 1 } },
    content: "inline*",
    group: "block",
    defining: true,
    parseDOM: [1, 2, 3, 4, 5, 6].map((level) => ({
      tag: `h${level}`,
      attrs: { level },
    })),
    toDOM: (node) => [`h${node.attrs.level}`, 0],
  },
  code_block: {
    content: "text*",
    group: "block",
    code: true,
    defining: true,
    marks: "",
    attrs: { params: { default: "" } },
    parseDOM: [
      {
        tag: "pre",
        preserveWhitespace: "full",
        getAttrs: (node) => {
          const el = node as HTMLElement;
          const code = el.querySelector("code");
          const langMatch = code?.className.match(/language-([\w+-]+)/);
          return { params: el.getAttribute("data-params") ?? langMatch?.[1] ?? "" };
        },
      },
    ],
    toDOM: (node) => [
      "pre",
      node.attrs.params ? { "data-params": node.attrs.params } : {},
      ["code", 0],
    ],
  },
  ordered_list: {
    content: "list_item+",
    group: "block",
    attrs: { order: { default: 1 }, tight: { default: true } },
    parseDOM: [
      {
        tag: "ol",
        getAttrs: (dom) => {
          const el = dom as HTMLElement;
          const start = el.getAttribute("start");
          return { order: start ? +start : 1, tight: true };
        },
      },
    ],
    toDOM: (node) => (node.attrs.order === 1 ? ["ol", 0] : ["ol", { start: node.attrs.order }, 0]),
  },
  bullet_list: {
    content: "list_item+",
    group: "block",
    attrs: { tight: { default: true } },
    parseDOM: [{ tag: "ul" }],
    toDOM: () => ["ul", 0],
  },
  list_item: {
    content: "paragraph block*",
    defining: true,
    parseDOM: [{ tag: "li" }],
    toDOM: () => ["li", 0],
  },
  text: { group: "inline" },
  hard_break: {
    inline: true,
    group: "inline",
    selectable: false,
    parseDOM: [{ tag: "br" }],
    toDOM: () => ["br"],
  },
  attachment: {
    inline: true,
    group: "inline",
    atom: true,
    selectable: true,
    attrs: {
      id: { default: "" },
      label: { default: "" },
      colorClass: { default: "text-positive" },
      kind: { default: "attachment" },
      // Only local editor history carries the file. DOM/clipboard attributes
      // are presentation, never a source of attachment data.
      item: { default: null },
    },
    parseDOM: [
      {
        tag: "span[data-draft-attachment], span[data-draft-skill]",
        getAttrs: (dom) => {
          const el = dom as HTMLElement;
          const isSkill = el.hasAttribute("data-draft-skill");
          return {
            id: el.getAttribute(isSkill ? "data-draft-skill" : "data-draft-attachment") ?? "",
            label: el.textContent ?? "",
            colorClass:
              el.className.match(/text-(?:kind-write|marker-image|positive|accent)/)?.[0] ??
              (isSkill ? "text-accent" : "text-positive"),
            kind: isSkill ? "skill" : "attachment",
          };
        },
      },
    ],
    toDOM: (node) => [
      "span",
      {
        ...(node.attrs.kind === "skill"
          ? { "data-draft-skill": node.attrs.id }
          : { "data-draft-attachment": node.attrs.id }),
        contenteditable: "false",
        class: `inline-block max-w-full truncate align-bottom font-semibold whitespace-nowrap ${node.attrs.colorClass}`,
      },
      node.attrs.label,
    ],
  },
};

const marks: Record<string, MarkSpec> = {
  link: {
    attrs: {
      href: {},
      title: { default: null },
    },
    inclusive: false,
    parseDOM: [
      {
        tag: "a[href]",
        getAttrs: (dom) => {
          const el = dom as HTMLElement;
          return { href: el.getAttribute("href"), title: el.getAttribute("title") };
        },
      },
    ],
    toDOM: (node) => [
      "a",
      {
        href: node.attrs.href,
        title: node.attrs.title,
        target: "_blank",
        rel: "noopener noreferrer",
      },
      0,
    ],
  },
  em: {
    parseDOM: [{ tag: "i" }, { tag: "em" }, { style: "font-style=italic" }],
    toDOM: () => ["em", 0],
  },
  strong: {
    parseDOM: [
      { tag: "strong" },
      {
        tag: "b",
        getAttrs: (node) => (node as HTMLElement).style.fontWeight !== "normal" && null,
      },
      {
        style: "font-weight=400",
        clearMark: (m) => m.type.name === "strong",
      },
      {
        style: "font-weight",
        getAttrs: (value) => /^(bold(er)?|[5-9]\d{2,})$/.test(value as string) && null,
      },
    ],
    toDOM: () => ["strong", 0],
  },
  strike: {
    parseDOM: [
      { tag: "s" },
      { tag: "del" },
      { tag: "strike" },
      { style: "text-decoration=line-through" },
    ],
    toDOM: () => ["s", 0],
  },
  code: {
    code: true,
    parseDOM: [{ tag: "code" }],
    toDOM: () => ["code", 0],
  },
};

export const draftSchema = new Schema({ nodes, marks });

const markdownEngine = new MarkdownIt("commonmark", { html: false, linkify: false }).enable(
  "strikethrough",
);

const markdownParser = new MarkdownParser(draftSchema, markdownEngine, {
  blockquote: { block: "blockquote" },
  paragraph: { block: "paragraph" },
  list_item: { block: "list_item" },
  bullet_list: {
    block: "bullet_list",
    getAttrs: (_, tokens, i) => ({ tight: listIsTight(tokens, i) }),
  },
  ordered_list: {
    block: "ordered_list",
    getAttrs: (tok, tokens, i) => ({
      order: +(tok.attrGet("start") ?? 1),
      tight: listIsTight(tokens, i),
    }),
  },
  heading: { block: "heading", getAttrs: (tok) => ({ level: +tok.tag.slice(1) }) },
  code_block: { block: "code_block", noCloseToken: true },
  fence: {
    block: "code_block",
    getAttrs: (tok) => ({ params: tok.info.trim() }),
    noCloseToken: true,
  },
  hr: { node: "horizontal_rule" },
  hardbreak: { node: "hard_break" },
  softbreak: { node: "hard_break" },
  em: { mark: "em" },
  strong: { mark: "strong" },
  s: { mark: "strike" },
  link: {
    mark: "link",
    getAttrs: (tok) => ({
      href: tok.attrGet("href"),
      title: tok.attrGet("title") || null,
    }),
  },
  code_inline: { mark: "code", noCloseToken: true },
});

function listIsTight(tokens: readonly { type: string; hidden?: boolean }[], i: number) {
  while (++i < tokens.length) {
    if (tokens[i].type !== "list_item_open") return Boolean(tokens[i].hidden);
  }
  return true;
}

export interface DraftSkill {
  start: number;
  name: string;
  path: string;
}

interface AtomicTokenMatch {
  item?: PendingAttachment;
  start: number;
  end: number;
  id: string;
  label: string;
  colorClass: string;
  kind: "attachment" | "skill";
}

function collectAtomicTokens(
  text: string,
  items: readonly PendingAttachment[],
  skills: readonly DraftSkill[],
): AtomicTokenMatch[] {
  const matches: AtomicTokenMatch[] = [];
  for (const item of items) {
    const label = attachmentPlaceholder(item);
    if (!label) continue;
    const colorClass = placeholderColour(item, label);
    let from = 0;
    while (from < text.length) {
      const idx = text.indexOf(label, from);
      if (idx < 0) break;
      matches.push({
        start: idx,
        end: idx + label.length,
        id: item.id,
        item,
        label,
        colorClass,
        kind: "attachment",
      });
      from = idx + label.length;
    }
  }
  for (const skill of skills) {
    const label = "$" + skill.name;
    if (
      text.startsWith(label, skill.start) &&
      (skill.start === 0 || /\s/.test(text[skill.start - 1])) &&
      !/[\w:-]/.test(text[skill.start + label.length] ?? "")
    ) {
      matches.push({
        start: skill.start,
        end: skill.start + label.length,
        id: skill.path || skill.name,
        label,
        colorClass: "text-accent",
        kind: "skill",
      });
    }
  }
  if (!matches.length) return matches;
  matches.sort((a, b) => a.start - b.start || b.end - a.end);
  const resolved: AtomicTokenMatch[] = [];
  let cursor = 0;
  for (const match of matches) {
    if (match.start < cursor) continue;
    resolved.push(match);
    cursor = match.end;
  }
  return resolved;
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function restoreSentinelsInNode(
  node: PMNode,
  tokens: readonly AtomicTokenMatch[],
  sentinelRe: RegExp,
  inCode = false,
): PMNode {
  const nodeIsCode = inCode || Boolean(node.type.spec.code);
  if (node.isText) return node;
  if (!node.content.size) return node;

  const children: PMNode[] = [];
  let changed = false;
  node.forEach((child) => {
    if (child.isText && child.text) {
      const childIsCode = nodeIsCode || child.marks.some((m) => m.type === draftSchema.marks.code);
      const replaced = splitTextWithSentinels(child, tokens, sentinelRe, childIsCode);
      if (replaced) {
        changed = true;
        children.push(...replaced);
        return;
      }
      children.push(child);
      return;
    }
    const next = restoreSentinelsInNode(child, tokens, sentinelRe, nodeIsCode);
    if (next !== child) changed = true;
    children.push(next);
  });
  return changed ? node.copy(Fragment.from(children)) : node;
}

function splitTextWithSentinels(
  textNode: PMNode,
  tokens: readonly AtomicTokenMatch[],
  sentinelRe: RegExp,
  literalOnly: boolean,
): PMNode[] | undefined {
  const text = textNode.text ?? "";
  sentinelRe.lastIndex = 0;
  let match = sentinelRe.exec(text);
  if (!match) return undefined;

  const out: PMNode[] = [];
  let cursor = 0;
  while (match) {
    const start = match.index;
    if (start > cursor) {
      out.push(draftSchema.text(text.slice(cursor, start), textNode.marks));
    }
    const kind = match[1];
    const num = Number(match[2]);
    if (kind === "S") {
      out.push(draftSchema.text(String.fromCharCode(num), textNode.marks));
    } else if (kind === "T") {
      const token = tokens[num];
      if (token) {
        if (literalOnly) {
          out.push(draftSchema.text(token.label, textNode.marks));
        } else {
          out.push(
            draftSchema.nodes.attachment.create(
              {
                id: token.id,
                item: token.item,
                label: token.label,
                colorClass: token.colorClass,
                kind: token.kind,
              },
              null,
              textNode.marks,
            ),
          );
        }
      }
    }
    cursor = start + match[0].length;
    match = sentinelRe.exec(text);
  }
  if (cursor < text.length) {
    out.push(draftSchema.text(text.slice(cursor), textNode.marks));
  }
  return out;
}

export function docMatchesAtomicTokens(
  doc: PMNode,
  text: string,
  items: readonly PendingAttachment[] = [],
  skills: readonly DraftSkill[] = [],
): boolean {
  const expected = collectAtomicTokens(text, items, skills);
  const actual: { id: string; label: string; colorClass: string; kind: string }[] = [];
  doc.descendants((node) => {
    if (node.type === draftSchema.nodes.attachment) {
      actual.push({
        id: String(node.attrs.id ?? ""),
        label: String(node.attrs.label ?? ""),
        colorClass: String(node.attrs.colorClass ?? ""),
        kind: String(node.attrs.kind ?? "attachment"),
      });
    }
  });
  if (actual.length !== expected.length) return false;
  for (let i = 0; i < expected.length; i++) {
    const a = actual[i];
    const b = expected[i];
    if (a.id !== b.id || a.label !== b.label || a.colorClass !== b.colorClass || a.kind !== b.kind)
      return false;
  }
  return true;
}

export function parseMarkdownToDoc(
  text: string,
  items: readonly PendingAttachment[] = [],
  skills: readonly DraftSkill[] = [],
): PMNode {
  if (!text) {
    return draftSchema.node("doc", null, [draftSchema.node("paragraph")]);
  }
  const tokens = collectAtomicTokens(text, items, skills);
  let prefix = "\uE000";
  while (text.includes(prefix)) prefix += "\uE000";

  let source = text;
  if (tokens.length) {
    let built = "";
    let cursor = 0;
    for (let i = 0; i < tokens.length; i++) {
      const token = tokens[i];
      built += text.slice(cursor, token.start) + `${prefix}T${i}\uE001`;
      cursor = token.end;
    }
    built += text.slice(cursor);
    source = built;
  }

  // Protect trailing spaces/tabs on content lines that CommonMark would strip
  // (e.g., the trailing space inserted after a completion or attachment token).
  let hasProtectedSpace = false;
  let inFence = false;
  source = source
    .split("\n")
    .map((line) => {
      if (/^\s*(?:```|~~~)/.test(line)) {
        inFence = !inFence;
        return line;
      }
      if (inFence) return line;
      const trimmed = line.trim();
      if (!trimmed || /^(?:(?:\*\s*){3,}|(?:-\s*){3,}|(?:_\s*){3,})$/.test(trimmed)) {
        return line;
      }
      return line.replace(/([ \t]+)$/, (spaces) => {
        hasProtectedSpace = true;
        let encoded = "";
        for (let i = 0; i < spaces.length; i++) {
          encoded += `${prefix}S${spaces.charCodeAt(i)}\uE001`;
        }
        return encoded;
      });
    })
    .join("\n");

  let doc = markdownParser.parse(source);
  if (tokens.length || hasProtectedSpace) {
    const sentinelRe = new RegExp(`${escapeRegExp(prefix)}([TS])(\\d+)\\uE001`, "g");
    doc = restoreSentinelsInNode(doc, tokens, sentinelRe);
  }
  return doc;
}

interface OffsetAnchor {
  pos: number;
  offset: number;
  len: number;
  kind: "text" | "atom" | "point";
}

export interface SerializedDraft {
  attachments: Map<string, PendingAttachment>;
  text: string;
  posToOffset: (pos: number) => number;
  offsetToPos: (offset: number) => number;
}

interface MarkLike {
  type: MarkType;
  attrs: Record<string, unknown>;
}

function markPrefix(mark: MarkLike) {
  switch (mark.type.name) {
    case "strong":
      return "**";
    case "em":
      return "*";
    case "strike":
      return "~~";
    case "code":
      return "`";
    case "link":
      return "[";
    default:
      return "";
  }
}

function markSuffix(mark: MarkLike) {
  switch (mark.type.name) {
    case "strong":
      return "**";
    case "em":
      return "*";
    case "strike":
      return "~~";
    case "code":
      return "`";
    case "link": {
      const href = String(mark.attrs.href ?? "");
      const title = mark.attrs.title ? ` "${String(mark.attrs.title)}"` : "";
      return `](${href}${title})`;
    }
    default:
      return "";
  }
}

function sameMark(a: MarkLike, b: MarkLike) {
  return a.type === b.type && (a.type.name !== "link" || a.attrs.href === b.attrs.href);
}

function serializeInline(
  parent: PMNode,
  contentStart: number,
  out: string[],
  anchors: OffsetAnchor[],
  state: { offset: number; attachments: Map<string, PendingAttachment> },
  linePrefix = "",
) {
  const push = (s: string) => {
    out.push(s);
    state.offset += s.length;
  };

  if (parent.childCount === 0) {
    anchors.push({ pos: contentStart, offset: state.offset, len: 0, kind: "point" });
    return;
  }

  let activeMarks: readonly MarkLike[] = [];

  const syncMarks = (nextMarks: readonly MarkLike[]) => {
    let common = 0;
    while (
      common < activeMarks.length &&
      common < nextMarks.length &&
      sameMark(activeMarks[common], nextMarks[common])
    ) {
      common++;
    }
    for (let i = activeMarks.length - 1; i >= common; i--) {
      push(markSuffix(activeMarks[i]));
    }
    for (let i = common; i < nextMarks.length; i++) {
      push(markPrefix(nextMarks[i]));
    }
    activeMarks = nextMarks;
  };

  parent.forEach((child, relOffset) => {
    const childPos = contentStart + relOffset;
    if (child.type.name === "hard_break") {
      syncMarks([]);
      const br = "\n" + linePrefix;
      anchors.push({ pos: childPos, offset: state.offset, len: br.length, kind: "atom" });
      push(br);
      return;
    }
    syncMarks(child.marks);
    if (child.isText && child.text) {
      anchors.push({
        pos: childPos,
        offset: state.offset,
        len: child.text.length,
        kind: "text",
      });
      push(child.text);
    } else if (child.type.name === "attachment") {
      const label = String(child.attrs.label ?? "");
      if (child.attrs.item) state.attachments.set(label, child.attrs.item);
      anchors.push({
        pos: childPos,
        offset: state.offset,
        len: label.length,
        kind: "atom",
      });
      push(label);
    }
  });
  syncMarks([]);
  anchors.push({
    pos: contentStart + parent.content.size,
    offset: state.offset,
    len: 0,
    kind: "point",
  });
}

export function serializeDoc(doc: PMNode): SerializedDraft {
  const out: string[] = [];
  const anchors: OffsetAnchor[] = [];
  const state = { offset: 0, attachments: new Map<string, PendingAttachment>() };

  const push = (s: string) => {
    if (!s) return;
    out.push(s);
    state.offset += s.length;
  };

  function writeBlocks(
    container: PMNode,
    containerContentStart: number,
    prefix: string,
    tight: boolean,
  ) {
    const sep = tight ? "\n" : "\n\n";
    container.forEach((child, relOffset, index) => {
      const childPos = containerContentStart + relOffset;
      if (index > 0) {
        push(sep);
        if (prefix && !tight) push(prefix.trimEnd());
      }
      writeBlock(child, childPos, index === 0 ? "" : prefix);
    });
  }

  function writeBlock(node: PMNode, pos: number, linePrefix: string) {
    const innerStart = pos + 1;
    switch (node.type.name) {
      case "paragraph": {
        if (linePrefix) push(linePrefix);
        serializeInline(node, innerStart, out, anchors, state, linePrefix);
        break;
      }
      case "heading": {
        if (linePrefix) push(linePrefix);
        push("#".repeat(Number(node.attrs.level ?? 1)) + " ");
        serializeInline(node, innerStart, out, anchors, state);
        break;
      }
      case "horizontal_rule": {
        if (linePrefix) push(linePrefix);
        anchors.push({ pos, offset: state.offset, len: 3, kind: "atom" });
        push("---");
        break;
      }
      case "code_block": {
        const params = String(node.attrs.params ?? "");
        const body = node.textContent;
        const fence = body.includes("```") ? "````" : "```";
        if (linePrefix) push(linePrefix);
        push(fence + params + "\n");
        if (node.childCount === 0) {
          anchors.push({ pos: innerStart, offset: state.offset, len: 0, kind: "point" });
        } else {
          node.forEach((child, relOffset) => {
            if (child.isText && child.text) {
              anchors.push({
                pos: innerStart + relOffset,
                offset: state.offset,
                len: child.text.length,
                kind: "text",
              });
              push(child.text);
            }
          });
        }
        if (body && !body.endsWith("\n")) push("\n");
        else if (!body) push("\n");
        if (linePrefix) push(linePrefix);
        push(fence);
        break;
      }
      case "blockquote": {
        const nextPrefix = linePrefix + "> ";
        node.forEach((child, relOffset, index) => {
          const childPos = innerStart + relOffset;
          if (index > 0) push("\n" + nextPrefix.trimEnd() + "\n");
          writeBlock(child, childPos, nextPrefix);
        });
        break;
      }
      case "bullet_list": {
        const tight = node.attrs.tight !== false;
        node.forEach((item, relOffset, index) => {
          const itemPos = innerStart + relOffset;
          if (index > 0) push(tight ? "\n" : "\n\n");
          push(linePrefix + "- ");
          writeListItem(item, itemPos, linePrefix + "  ", tight);
        });
        break;
      }
      case "ordered_list": {
        const tight = node.attrs.tight !== false;
        const start = Number(node.attrs.order ?? 1);
        node.forEach((item, relOffset, index) => {
          const itemPos = innerStart + relOffset;
          if (index > 0) push(tight ? "\n" : "\n\n");
          const marker = `${start + index}. `;
          push(linePrefix + marker);
          writeListItem(item, itemPos, linePrefix + " ".repeat(marker.length), tight);
        });
        break;
      }
      default: {
        if (linePrefix) push(linePrefix);
        serializeInline(node, innerStart, out, anchors, state);
      }
    }
  }

  function writeListItem(item: PMNode, itemPos: number, indent: string, tight: boolean) {
    const itemInnerStart = itemPos + 1;
    item.forEach((child, relOffset, index) => {
      const childPos = itemInnerStart + relOffset;
      if (index === 0) {
        writeBlock(child, childPos, "");
      } else {
        push(
          tight && (child.type.name === "bullet_list" || child.type.name === "ordered_list")
            ? "\n"
            : "\n\n",
        );
        writeBlock(child, childPos, indent);
      }
    });
  }

  writeBlocks(doc, 0, "", false);
  const text = out.join("");

  function posToOffset(pos: number): number {
    let best = 0;
    for (const anchor of anchors) {
      if (anchor.kind === "text") {
        if (pos >= anchor.pos && pos <= anchor.pos + anchor.len) {
          return anchor.offset + (pos - anchor.pos);
        }
        if (pos > anchor.pos + anchor.len) {
          best = anchor.offset + anchor.len;
        }
      } else if (anchor.kind === "atom") {
        if (pos === anchor.pos) return anchor.offset;
        if (pos >= anchor.pos + 1) best = anchor.offset + anchor.len;
      } else {
        if (pos >= anchor.pos) best = anchor.offset;
      }
    }
    return Math.min(text.length, Math.max(0, best));
  }

  function offsetToPos(offset: number): number {
    const clamped = Math.min(text.length, Math.max(0, offset));
    let best = Math.min(1, doc.content.size);
    for (const anchor of anchors) {
      if (anchor.kind === "text") {
        if (clamped >= anchor.offset && clamped <= anchor.offset + anchor.len) {
          return anchor.pos + (clamped - anchor.offset);
        }
        if (clamped > anchor.offset + anchor.len) {
          best = anchor.pos + anchor.len;
        }
      } else if (anchor.kind === "atom") {
        if (clamped <= anchor.offset) return anchor.pos;
        if (clamped < anchor.offset + anchor.len) return anchor.pos + 1;
        best = anchor.pos + 1;
      } else {
        if (clamped >= anchor.offset) best = anchor.pos;
      }
    }
    return Math.min(doc.content.size, Math.max(0, best));
  }

  return { text, attachments: state.attachments, posToOffset, offsetToPos };
}

function inlineMarkInputRule(regex: RegExp, markType: MarkType): InputRule {
  return new InputRule(regex, (state, match, start, end) => {
    const { $from } = state.selection;
    if ($from.parent.type.spec.code || markType.isInSet($from.marks())) return null;
    if (draftSchema.marks.code.isInSet($from.marks())) return null;
    const full = match[0];
    const inner = match[1];
    if (!inner) return null;
    const prefixLen =
      full.length -
      inner.length -
      (full.endsWith("**") || full.endsWith("__") || full.endsWith("~~") ? 4 : 2);
    const markStart = start + Math.max(0, prefixLen);
    const tr = state.tr.delete(markStart, end);
    tr.insertText(inner, markStart);
    tr.addMark(markStart, markStart + inner.length, markType.create());
    tr.removeStoredMark(markType);
    return tr;
  });
}

function buildMarkdownInputRules() {
  const { nodes: n, marks: m } = draftSchema;
  return inputRules({
    rules: [
      // Headings: # through ######
      textblockTypeInputRule(/^(#{1,6})\s$/, n.heading, (match) => ({
        level: match[1].length,
      })),
      // Blockquote: >
      wrappingInputRule(/^\s*>\s$/, n.blockquote),
      // Ordered list: 1.
      wrappingInputRule(
        /^\s*(\d+)\.\s$/,
        n.ordered_list,
        (match) => ({ order: +match[1], tight: true }),
        (match, node) => node.childCount + node.attrs.order === +match[1],
      ),
      // Bullet list: -, *, +
      wrappingInputRule(/^\s*([-+*])\s$/, n.bullet_list, () => ({ tight: true })),
      // Fenced code block: ```lang + space
      textblockTypeInputRule(/^```([a-zA-Z0-9_+-]*)\s$/, n.code_block, (match) => ({
        params: match[1] ?? "",
      })),
      // Horizontal rule: --- or *** or ___ + space
      new InputRule(/^(?:---|___|\*\*\*)\s$/, (state, _match, start) => {
        const $start = state.doc.resolve(start);
        const before = $start.before();
        const tr = state.tr.replaceWith(before, $start.after(), [
          n.horizontal_rule.create(),
          n.paragraph.create(),
        ]);
        return tr.setSelection(TextSelection.near(tr.doc.resolve(before + 2)));
      }),
      // Inline marks
      inlineMarkInputRule(/(?:^|[^*])\*\*([^*\n]+)\*\*$/, m.strong),
      inlineMarkInputRule(/(?:^|[^\w_])__([^_\n]+)__$/, m.strong),
      inlineMarkInputRule(/(?:^|[^*])\*([^*\n]+)\*$/, m.em),
      inlineMarkInputRule(/(?:^|[^\w_])_([^_\n]+)_$/, m.em),
      inlineMarkInputRule(/~~([^~\n]+)~~$/, m.strike),
      inlineMarkInputRule(/`([^`\n]+)`$/, m.code),
    ],
  });
}

function enterCodeFence(): Command {
  return (state, dispatch) => {
    const { $from, empty } = state.selection;
    if (!empty || $from.parent.type !== draftSchema.nodes.paragraph) return false;
    const match = $from.parent.textContent.match(/^```([a-zA-Z0-9_+-]*)$/);
    if (!match) return false;
    if (dispatch) {
      const from = $from.before();
      const to = $from.after();
      const node = draftSchema.nodes.code_block.create({ params: match[1] ?? "" });
      const tr = state.tr.replaceWith(from, to, node);
      tr.setSelection(TextSelection.create(tr.doc, from + 1));
      dispatch(tr.scrollIntoView());
    }
    return true;
  };
}

function insertNewlineInCodeBlock(): Command {
  return (state, dispatch) => {
    const { $from } = state.selection;
    if ($from.parent.type !== draftSchema.nodes.code_block) return false;
    if (dispatch) {
      dispatch(state.tr.insertText("\n").scrollIntoView());
    }
    return true;
  };
}

function exitCodeBlockDown(): Command {
  return (state, dispatch) => {
    const { $from, empty } = state.selection;
    if (!empty || $from.parent.type !== draftSchema.nodes.code_block) return false;
    if ($from.parentOffset !== $from.parent.content.size) return false;
    const after = $from.after();
    if (after < state.doc.content.size) return false;
    if (dispatch) {
      const tr = state.tr.insert(after, draftSchema.nodes.paragraph.create());
      tr.setSelection(TextSelection.create(tr.doc, after + 1));
      dispatch(tr.scrollIntoView());
    }
    return true;
  };
}

const graphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });

function exitInlineMarkEdge(direction: "left" | "right"): Command {
  return (state, dispatch, view) => {
    const { $from, empty } = state.selection;
    if (!empty || $from.parent.type.spec.code) return false;
    const activeMarks = state.storedMarks ?? $from.marks();
    if (activeMarks.length === 0) return false;
    // At a shared boundary ProseMirror inherits the marks on the left.
    // Land inside the code first; the next Left exits without moving.
    const before = direction === "left" ? $from.nodeBefore : null;
    if (before?.text && draftSchema.marks.code.isInSet(before.marks)) {
      const text = before.text;
      if (graphemes.segment(text).containing(0)?.segment === text) {
        const start = $from.pos - text.length;
        dispatch?.(
          state.tr
            .setSelection(TextSelection.create(state.doc, start))
            .setStoredMarks(before.marks)
            .scrollIntoView(),
        );
        // Stored marks control typing, but the browser also needs the code side.
        if (dispatch && view) {
          const { node, offset } = view.domAtPos(start, 1);
          view.dom.ownerDocument.getSelection()?.collapse(node, offset);
        }
        return true;
      }
    }
    const adjacent = direction === "right" ? $from.nodeAfter : before;
    const adjacentMarks = adjacent?.marks ?? [];
    const remaining = activeMarks.filter((mark) => mark.isInSet(adjacentMarks));
    if (remaining.length === activeMarks.length) return false;
    if (dispatch) {
      dispatch(state.tr.setStoredMarks(remaining));
    }
    return true;
  };
}

function markEdgeCaretPlugin(): Plugin {
  return new Plugin({
    appendTransaction(transactions, oldState, newState) {
      const pasted = transactions.some((tr) => tr.docChanged && tr.getMeta("uiEvent") === "paste");
      if (!pasted) return null;
      const { $from, empty } = newState.selection;
      if (!empty || $from.parent.type.spec.code) return null;
      const marksBefore = oldState.storedMarks ?? oldState.selection.$from.marks();
      const marksAfter = newState.storedMarks ?? $from.marks();
      if (Mark.sameSet(marksBefore, marksAfter)) return null;
      const { tr } = newState;
      return tr.setStoredMarks(marksBefore);
    },
    props: {
      decorations(state) {
        const { $from, empty } = state.selection;
        if (!empty || $from.parent.type.spec.code) return null;
        const activeMarks = state.storedMarks ?? $from.marks();
        const beforeMarks = $from.nodeBefore?.marks ?? [];
        const afterMarks = $from.nodeAfter?.marks ?? [];
        const exitedLeft = beforeMarks.some((m) => !m.isInSet(activeMarks));
        const exitedRight = afterMarks.some((m) => !m.isInSet(activeMarks));
        if (exitedLeft) {
          const widget = Decoration.widget($from.pos, () => document.createElement("span"), {
            side: -1,
            marks: activeMarks,
          });
          return DecorationSet.create(state.doc, [widget]);
        }
        if (exitedRight) {
          const widget = Decoration.widget($from.pos, () => document.createElement("span"), {
            side: 1,
            marks: activeMarks,
          });
          return DecorationSet.create(state.doc, [widget]);
        }
        return null;
      },
    },
  });
}

function deleteAtomBackward(): Command {
  return (state, dispatch) => {
    const { $from, empty } = state.selection;
    if (!empty) return false;
    const before = $from.nodeBefore;
    if (!before || before.type !== draftSchema.nodes.attachment) return false;
    if (dispatch) {
      dispatch(state.tr.delete($from.pos - before.nodeSize, $from.pos).scrollIntoView());
    }
    return true;
  };
}

function deleteAtomForward(): Command {
  return (state, dispatch) => {
    const { $from, empty } = state.selection;
    if (!empty) return false;
    const after = $from.nodeAfter;
    if (!after || after.type !== draftSchema.nodes.attachment) return false;
    if (dispatch) {
      dispatch(state.tr.delete($from.pos, $from.pos + after.nodeSize).scrollIntoView());
    }
    return true;
  };
}

function backspaceAtBlockStart(): Command {
  return (state, dispatch) => {
    const { $from, empty } = state.selection;
    if (!empty || $from.parentOffset !== 0) return false;
    const { heading, code_block, paragraph } = draftSchema.nodes;
    if ($from.parent.type === heading) {
      return setBlockType(paragraph)(state, dispatch);
    }
    if ($from.parent.type === code_block && $from.parent.content.size === 0) {
      return setBlockType(paragraph)(state, dispatch);
    }
    return false;
  };
}

function softNewlineOrSplit(): Command {
  return chainCommands(
    enterCodeFence(),
    insertNewlineInCodeBlock(),
    splitListItem(draftSchema.nodes.list_item),
    liftEmptyBlock,
    splitBlock,
  );
}

function tabInEditor(): Command {
  return (state, dispatch) => {
    const { $from } = state.selection;
    if ($from.parent.type === draftSchema.nodes.code_block) {
      if (dispatch) dispatch(state.tr.insertText("  "));
      return true;
    }
    return sinkListItem(draftSchema.nodes.list_item)(state, dispatch);
  };
}

export function isInsideCodeBlock(state: EditorState): boolean {
  return state.selection.$from.parent.type === draftSchema.nodes.code_block;
}

export function isCodeFenceLine(state: EditorState): boolean {
  const { $from, empty } = state.selection;
  return (
    empty &&
    $from.parent.type === draftSchema.nodes.paragraph &&
    /^```([a-zA-Z0-9_+-]*)$/.test($from.parent.textContent)
  );
}

export function isDocEmpty(doc: PMNode): boolean {
  return (
    doc.childCount === 1 &&
    doc.firstChild?.type === draftSchema.nodes.paragraph &&
    doc.firstChild.content.size === 0
  );
}

const markdownPasteSignal =
  /(?:^|\n)(?:#{1,6}\s|\s*[-+*]\s|\s*\d+\.\s|\s*>\s|```|---\s*$)|\*\*[^*\n]+\*\*|~~[^~\n]+~~|`[^`\n]+`|\[[^\]\n]+\]\(https?:\/\/[^)\s]+\)/;

export function looksLikeMarkdown(text: string): boolean {
  return markdownPasteSignal.test(text);
}

export function handleSmartPaste(view: EditorView, event: ClipboardEvent): boolean {
  const data = event.clipboardData;
  if (!data) return false;

  const plain = data.getData("text/plain");
  const html = data.getData("text/html");

  const files = data.files?.length
    ? Array.from(data.files)
    : Array.from(data.items ?? []).flatMap((item) => item.getAsFile() ?? []);
  if (files.length) {
    event.preventDefault();
    const { $from, $to } = view.state.selection;
    // Fenced code accepts only text. Keep its suffix inside the fence
    // and put file tokens in a paragraph immediately after it.
    const inCode = isInsideCodeBlock(view.state);
    const before = inCode ? null : $from.nodeBefore;
    const after = inCode ? null : $to.nodeAfter;
    const content: PMNode[] = [];
    if (plain && !inCode) content.push(draftSchema.text(plain));
    if (!inCode && (plain ? !/\s$/.test(plain) : before && !/\s$/.test(before.text ?? ""))) {
      content.push(draftSchema.text(" "));
    }
    let used =
      view.state.doc.textBetween(
        0,
        view.state.doc.content.size,
        "\n",
        (node) => node.attrs.label ?? "",
      ) + plain;
    for (const file of files) {
      const item: PendingAttachment = { id: newIdentity(), file };
      const label = labelAttachment(item, used);
      item.placeholder = label;
      used += label;
      content.push(
        draftSchema.nodes.attachment.create({
          id: item.id,
          label,
          item,
          colorClass: placeholderColour(item, label),
        }),
      );
      content.push(draftSchema.text(" "));
    }
    if (/^\s/.test(after?.text ?? "")) content.pop();
    const tr = view.state.tr;
    if (inCode) {
      if (plain) tr.insertText(plain);
      const at = tr.selection.$from.after();
      const paragraph = draftSchema.nodes.paragraph.create(null, content);
      tr.insert(at, paragraph);
      tr.setSelection(TextSelection.create(tr.doc, at + 1 + paragraph.content.size));
    } else {
      tr.replaceSelection(new Slice(Fragment.from(content), 0, 0));
    }
    view.dispatch(closeHistory(tr).scrollIntoView());
    view.dispatch(closeHistory(view.state.tr));
    return true;
  }

  // Inside a code block, always paste verbatim plain text.
  if (isInsideCodeBlock(view.state)) {
    if (!plain) return false;
    event.preventDefault();
    view.dispatch(view.state.tr.insertText(plain).scrollIntoView());
    return true;
  }

  // Pasting a URL over selected text turns it into a Markdown link.
  const { from, to, empty } = view.state.selection;
  if (!empty && plain && /^https?:\/\/\S+$/.test(plain.trim())) {
    event.preventDefault();
    const tr = view.state.tr.addMark(
      from,
      to,
      draftSchema.marks.link.create({ href: plain.trim() }),
    );
    view.dispatch(tr.scrollIntoView());
    return true;
  }

  // Plain-text Markdown paste (when no rich HTML is present): parse into rich nodes.
  if (!html && plain && looksLikeMarkdown(plain)) {
    event.preventDefault();
    const marksBefore = view.state.storedMarks ?? view.state.selection.$from.marks();
    const parsed = parseMarkdownToDoc(plain);
    const singleParagraph =
      parsed.childCount === 1 && parsed.firstChild?.type === draftSchema.nodes.paragraph;
    const slice = singleParagraph
      ? new Slice(parsed.firstChild!.content, 0, 0)
      : new Slice(parsed.content, 0, 0);
    const tr = view.state.tr.replaceSelection(slice);
    if (tr.selection.empty && tr.selection.$from.parent.type !== draftSchema.nodes.code_block) {
      const marksAfter = tr.selection.$from.marks();
      if (!Mark.sameSet(marksBefore, marksAfter)) {
        tr.setStoredMarks(marksBefore);
      }
    }
    view.dispatch(tr.scrollIntoView());
    return true;
  }

  return false;
}

export function createEditorState(
  text: string,
  items: readonly PendingAttachment[],
  touch: boolean,
  skills: readonly DraftSkill[] = [],
): EditorState {
  const { nodes: n, marks: m } = draftSchema;
  const splitCommand = softNewlineOrSplit();

  const keys: Record<string, Command> = {
    "Mod-z": undo,
    "Mod-Shift-z": redo,
    "Mod-y": redo,
    "Mod-b": toggleMark(m.strong),
    "Mod-i": toggleMark(m.em),
    "Mod-e": toggleMark(m.code),
    "Mod-Shift-x": toggleMark(m.strike),
    "Mod-Shift-7": wrapInList(n.ordered_list),
    "Mod-Shift-8": wrapInList(n.bullet_list),
    "Mod-Shift-9": wrapIn(n.blockquote),
    Tab: tabInEditor(),
    "Shift-Tab": liftListItem(n.list_item),
    Backspace: chainCommands(deleteAtomBackward(), backspaceAtBlockStart()),
    Delete: deleteAtomForward(),
    ArrowLeft: exitInlineMarkEdge("left"),
    ArrowRight: exitInlineMarkEdge("right"),
    ArrowDown: exitCodeBlockDown(),
    "Shift-Enter": splitCommand,
    "Mod-Shift-Enter": exitCode,
  };

  if (touch) {
    keys.Enter = splitCommand;
  } else {
    keys.Enter = chainCommands(enterCodeFence(), insertNewlineInCodeBlock());
  }

  return EditorState.create({
    doc: parseMarkdownToDoc(text, items, skills),
    plugins: [
      history(),
      buildMarkdownInputRules(),
      keymap(keys),
      keymap(baseKeymap),
      markEdgeCaretPlugin(),
      new Plugin({
        props: {
          attributes: (state) => ({
            class: isDocEmpty(state.doc) ? "draft-prose is-empty" : "draft-prose",
          }),
        },
      }),
    ],
  });
}
