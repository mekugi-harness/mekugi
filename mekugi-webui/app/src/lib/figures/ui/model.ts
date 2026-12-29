import type { FigureCell, ParsedFigure } from "../../figure";
import { unifiedDiff } from "../../diff";
import { bars } from "../measurements/model";
import { parse as cards } from "../cards/model";
import { isCell, isRecord, parseSources, type Source } from "../shared/model";
import type { UiHostAction } from "./actions";
import { check, checkTree, evaluator, number, type Row } from "./expressions";

type RecordData = Record<string, unknown>;
type Leaf = (spec: RecordData) => ParsedFigure;
type Control = { label: string; target: string };
type Content =
  | {
      kind: "Stack" | "Row" | "Grid" | "Cards" | "Card" | "Details";
      children: Node[];
      label: string;
      columns: number;
    }
  | { kind: "Divider" }
  | { kind: "Pending"; component: string }
  | { kind: "Math"; tex: string; display: boolean }
  | { kind: "Text" | "Value" | "Heading" | "Markdown" | "Badge" | "Code"; text: string }
  | { kind: "Image"; src: string; alt: string; local: boolean }
  | { kind: "Link"; link: Source }
  | {
      kind: "Sources";
      links: Source[];
      files: { label: string; path: string; line?: number }[];
    }
  | {
      kind: "Checklist";
      items: { label: string; checked: boolean; detail: string }[];
    }
  | { kind: "ActionButton"; label: string; action: UiHostAction }
  | { kind: "Diff"; diff: string }
  | { kind: "Metric"; label: string; value: string }
  | { kind: "Display"; figure: ParsedFigure; toolbar: boolean }
  | { kind: "Empty" }
  | (Control & {
      kind: "Slider";
      value: number;
      min: number;
      max: number;
      step: number;
      unit: string;
    })
  | (Control & {
      kind: "Select" | "Tabs";
      options: FigureCell[];
      labels: string[];
      value: FigureCell;
    })
  | (Control & { kind: "Toggle"; value: boolean })
  | (Control & { kind: "Input"; value: string })
  | (Control & { kind: "Button"; next: FigureCell });
type Item = Content & { title: string };
type Node = Item & { key: string };

export type Frame = {
  nodes: Node[];
  change: (target: string, value: FigureCell) => Frame | null;
};
export type Model = {
  family: "ui";
  initial: Frame;
  resume: (edits: ReadonlyMap<string, FigureCell>) => Frame;
};

function text(value: unknown = "") {
  check(isCell(value));
  return String(value ?? "");
}

export function amount(value: FigureCell, unit: string) {
  return text(value) + (!unit || unit === "%" ? "" : " ") + unit;
}

function display(kind: string, props: RecordData, spend: (cost: number) => void): Content {
  const { data, x, y } = props;
  const unit = text(props.unit);
  check(Array.isArray(data) && data.length <= 256 && data.every(isRecord));
  if (!data.length) return { kind: "Empty" };
  const title = text(props.title);

  let figure: ParsedFigure;
  if (kind === "Table") {
    const columns = props.columns ?? Object.keys(data[0]);
    check(Array.isArray(columns) && columns.length > 0 && columns.length <= 32);
    check(
      columns.every((c) => typeof c === "string" && c.trim()) &&
        new Set(columns).size === columns.length,
    );
    // Even a sparse record creates a cell for each displayed column.
    spend(data.length * columns.length * 16);
    const rows = data.map((row) =>
      columns.map((column) => {
        if (!Object.hasOwn(row, column)) return null;
        const cell = row[column];
        check(isCell(cell));
        return cell;
      }),
    );
    figure = { kind: "table", version: 1, title, columns, rows };
  } else {
    check(typeof x === "string" && typeof y === "string");
    spend(data.length * (unit.length + 32));
    const readings = data.map((row) => {
      check(Object.hasOwn(row, x) && Object.hasOwn(row, y));
      const value = number(row[y]);
      const exact = amount(value, unit);
      return { label: text(row[x]), value, exact, display: exact, fact: "neutral" as const };
    });
    if (kind === "LineChart") {
      figure = {
        kind: "trend",
        version: 1,
        title,
        unit,
        labels: readings.map((r) => r.label),
        series: [{ name: y, values: readings.map((r) => r.value) }],
      };
    } else {
      figure = { kind: "family", version: 1, title, model: bars(readings) };
    }
  }
  return { kind: "Display", figure, toolbar: false };
}

// Resolve counts from the frame's actual checks, in compiler priority order.
function tally(p: RecordData) {
  const order = p.checkOrder;
  const rows = p.type === "pr" ? p.checks : p.items;
  check(Array.isArray(order) && order.every((key) => typeof key === "string"));
  check(Array.isArray(rows) && rows.length <= 64);
  const counts = Object.fromEntries(order.map((key) => [key, 0]));
  for (const row of rows) {
    check(isRecord(row) && typeof row.state === "string" && Object.hasOwn(counts, row.state));
    counts[row.state]++;
  }
  counts.total = rows.length;
  if (p.type === "pr") p.checkCounts = counts;
  else {
    p.counts = counts;
    p.aggregate = order.find((key) => counts[key]);
  }
  delete p.checkOrder;
}

function parseHostAction(raw: unknown): UiHostAction | null {
  if (!isRecord(raw) || typeof raw.kind !== "string" || !Array.isArray(raw.args)) return null;
  const args = raw.args;
  switch (raw.kind) {
    case "open_change": {
      if (args.length !== 1 || typeof args[0] !== "string" || !args[0].trim()) return null;
      return { kind: "open_change", changeId: args[0].trim() };
    }
    case "open_file": {
      if (
        (args.length !== 1 && args.length !== 2) ||
        typeof args[0] !== "string" ||
        !args[0].trim()
      )
        return null;
      if (args.length === 2) {
        const line = Number(args[1]);
        if (!Number.isInteger(line) || line < 1) return null;
        return { kind: "open_file", path: args[0].trim(), line };
      }
      return { kind: "open_file", path: args[0].trim() };
    }
    case "reference": {
      if (args.length !== 1 || typeof args[0] !== "string" || !args[0].trim()) return null;
      return { kind: "reference", text: args[0] };
    }
    case "draft_prompt": {
      if (args.length !== 1 || typeof args[0] !== "string" || !args[0].trim()) return null;
      return { kind: "draft_prompt", text: args[0] };
    }
    case "submit_choice": {
      if (args.length === 1 && isCell(args[0]) && String(args[0] ?? "").trim()) {
        return { kind: "submit_choice", value: String(args[0]) };
      }
      if (
        args.length === 2 &&
        typeof args[0] === "string" &&
        args[0].trim() &&
        isCell(args[1]) &&
        String(args[1] ?? "").trim()
      ) {
        return { kind: "submit_choice", questionId: args[0].trim(), value: String(args[1]) };
      }
      return null;
    }
    default:
      return null;
  }
}

function control(
  kind: unknown,
  props: RecordData,
  p: RecordData,
  local: RecordData,
  content: () => string,
): Content {
  if (kind === "Button" && p.action !== undefined) {
    const action = parseHostAction(p.action);
    const label = text(p.label) || content();
    check(action && label);
    return { kind: "ActionButton", label, action: action! };
  }
  const target = kind === "Button" ? props.onClick : props.onChange;
  check(typeof target === "string" && Object.hasOwn(local, target));
  if (kind === "Button") {
    const label = text(p.label) || content();
    check(isCell(p.next) && label);
    return { kind, target, label, next: p.next };
  }
  const label = text(p.label) || target;
  const value = p.value;
  check(isRecord(props.value) && props.value.ref === target && isCell(value));
  switch (kind) {
    case "Slider": {
      const min = number(p.min ?? 0),
        max = number(p.max ?? 100),
        step = number(p.step ?? 1);
      check(
        typeof value === "number" &&
          min < max &&
          Number.isFinite(max - min) &&
          value >= min &&
          value <= max &&
          step > 0,
      );
      return { kind, target, label, value, min, max, step, unit: text(p.unit) };
    }
    case "Tabs":
    case "Select": {
      const { options, labels } = p;
      check(Array.isArray(options) && options.every(isCell) && options.includes(value));
      check(labels === undefined || (Array.isArray(labels) && labels.length === options.length));
      const names = options.map((option, i) => {
        const name = labels?.[i];
        if (name == null) return String(option);
        check(typeof name === "string" && name.trim());
        return name;
      });
      return { kind, target, label, value, options, labels: names };
    }
    case "Toggle":
      check(typeof value === "boolean");
      return { kind, target, label, value };
    case "Input":
      check(typeof value === "string");
      return { kind, target, label, value };
    default:
      throw new Error("Unknown component");
  }
}

// Decode frozen data into typed renderer inputs. A failed update never
// replaces the last usable frame or affects another response.
function render(
  local: RecordData,
  bindings: unknown[],
  nodes: unknown[],
  parseLeaf: Leaf,
): Frame | null {
  try {
    const { resolve, spend, rowIndex } = evaluator(local, bindings);
    let count = 0;

    // Use template paths, not visible positions: a disappearing branch
    // must not move focus, disclosures or checklist edits to its neighbor.
    function group(components: unknown[], parent = "", row?: Row): Node[] {
      const children: Node[] = [];
      function expand(raw: unknown, key: string, scope?: Row) {
        check(isRecord(raw));
        if (raw.kind === "If") {
          const { props, children: arms } = raw;
          check(isRecord(props) && Array.isArray(arms) && (arms.length === 1 || arms.length === 2));
          const arm = resolve(props.test, scope) ? 0 : 1;
          if (arm < arms.length) expand(arms[arm], key + "?" + arm, scope);
        } else if (raw.kind === "Repeat") {
          check(
            !scope &&
              isRecord(raw.props) &&
              Array.isArray(raw.children) &&
              raw.children.length === 1,
          );
          const { as: name, data } = raw.props;
          const items = resolve(data);
          check(typeof name === "string" && name && Array.isArray(items));
          for (const [i, item] of items.entries()) {
            expand(raw.children[0], key + ":" + rowIndex(items, i), { name, item });
          }
        } else {
          children.push({ ...node(raw, key, scope), key });
        }
      }
      for (const [slot, raw] of components.entries()) expand(raw, parent + "/" + slot, row);
      return children;
    }

    function node(raw: unknown, key: string, row?: Row): Item {
      check(++count <= 256 && isRecord(raw));
      const { kind, props = {}, children = [] } = raw;
      check(isRecord(props) && Array.isArray(children));
      check(typeof kind === "string");
      if (children.length)
        check(
          [
            "Row",
            "Stack",
            "Grid",
            "Cards",
            "Card",
            "Details",
            "Text",
            "Heading",
            "Markdown",
            "Code",
            "Badge",
            "Button",
          ].includes(kind),
        );
      if (kind === "Image") {
        const { src, alt } = props;
        check(typeof src === "string" && typeof alt === "string" && alt.trim());
        spend(src.length + alt.length);
        const isData = src.startsWith("data:");
        if (isData) {
          check(cards({ items: [{ title: "Image", thumbnail: { data: src, alt } }] }));
        } else {
          check(
            src.trim() &&
              src.length <= 512 &&
              !/^https?:\/\//i.test(src) &&
              !/\.(?!png$|jpe?g$|webp$)[^.]+$/i.test(src),
          );
        }
        return { kind, title: text(resolve(props.title ?? "", row)), src, alt, local: !isData };
      }
      const p: RecordData = Object.fromEntries(
        Object.entries(props).map(([k, v]) => [k, resolve(v, row)]),
      );
      const title = text(p.title);
      const content = () =>
        children
          .map((child) => {
            const part = node(child, key, row);
            check(part.kind === "Value" || part.kind === "Text");
            return part.text;
          })
          .join("");
      switch (kind) {
        case "Row":
        case "Stack":
        case "Grid":
        case "Card":
        case "Cards":
        case "Details": {
          if (kind === "Details") check(children.length && text(p.label));
          const columns = number(p.columns ?? 2);
          check(Number.isInteger(columns) && columns >= 1 && columns <= 12);
          const items = group(children, key, row);
          if (kind === "Cards") {
            check(items.every((item) => item.kind === "Card" || item.kind === "Pending"));
            if (!items.length) return { kind: "Empty", title };
          }
          return { kind, title, children: items, columns, label: text(p.label) };
        }
        case "Pending":
          check(typeof p.for === "string" && p.for.length > 0);
          return { kind, title, component: p.for };
        case "Math": {
          // Native validation checks literals. An expression can still
          // resolve to a non-formula without invalidating nearby controls.
          const tex = typeof p.tex === "number" && isRecord(props.tex) ? text(p.tex) : p.tex;
          if (typeof tex !== "string" || !tex.trim()) {
            check(isRecord(props.tex));
            return { kind: "Text", title, text: "Formula unavailable" };
          }
          if (p.display !== undefined && typeof p.display !== "boolean") {
            check(isRecord(props.display));
            return { kind: "Text", title, text: "Formula unavailable" };
          }
          return { kind, title, tex, display: p.display ?? false };
        }
        case "Divider":
          return { kind, title };
        case "Value":
          check(isCell(p.value));
          return { kind, title, text: text(p.value) };
        case "Text":
        case "Heading":
        case "Markdown":
        case "Badge":
          return { kind, title, text: content() };
        case "Code": {
          const body = typeof p.text === "string" ? p.text : content();
          const codeTitle = title || (typeof p.path === "string" ? p.path : "");
          return { kind, title: codeTitle, text: body };
        }
        case "Checklist": {
          const rawItems = p.items;
          check(Array.isArray(rawItems) && rawItems.length <= 64);
          spend(rawItems.length * 16);
          const items = rawItems.map((entry) => {
            if (typeof entry === "string") {
              check(entry.trim());
              return { label: entry, checked: false, detail: "" };
            }
            check(isRecord(entry) && typeof entry.label === "string" && entry.label.trim());
            const checked = entry.checked === undefined ? false : entry.checked;
            check(typeof checked === "boolean");
            const detail = entry.detail === undefined ? "" : text(entry.detail);
            return { label: entry.label, checked, detail };
          });
          return { kind, title, items };
        }
        case "Sources": {
          const rawItems = p.items;
          check(Array.isArray(rawItems) && rawItems.length <= 16);
          spend(rawItems.length * 16);
          const links: Source[] = [];
          const files: { label: string; path: string; line?: number }[] = [];
          for (const entry of rawItems) {
            check(isRecord(entry) && typeof entry.label === "string" && entry.label.trim());
            if (typeof entry.url === "string") {
              const parsed = parseSources([{ label: entry.label, url: new URL(entry.url).href }]);
              check(parsed && parsed.length === 1);
              links.push(parsed![0]);
            } else if (typeof entry.path === "string" && entry.path.trim()) {
              const line = entry.line === undefined ? undefined : number(entry.line);
              if (line !== undefined) check(Number.isInteger(line) && line >= 1);
              files.push({ label: entry.label, path: entry.path.trim(), line });
            } else {
              throw new Error("Source requires url or path");
            }
          }
          return { kind, title, links, files };
        }
        case "Metric":
          check(isCell(p.value));
          return { kind, title, label: text(p.label), value: amount(p.value, text(p.unit)) };
        case "Diff": {
          if (typeof p.diff === "string") {
            check(p.diff.split("\n").length <= 2048);
            return { kind, title, diff: p.diff };
          }
          if (typeof p.changeId === "string" && p.changeId.trim()) {
            return { kind, title: title || p.changeId.trim(), diff: "" };
          }
          const { before, after } = p;
          check(typeof before === "string" && typeof after === "string");
          const diff = unifiedDiff(before, after);
          check(diff.split("\n").length <= 2048);
          return { kind, title, diff };
        }
        case "Link": {
          check(typeof p.url === "string");
          const links = parseSources([{ label: p.label, url: new URL(p.url).href }]);
          check(links);
          return { kind, title, link: links[0] };
        }
        case "Display": {
          check(typeof props.type === "string" && props.type !== "report" && props.type !== "ui");
          if (Array.isArray(p.items) && !p.items.length) return { kind: "Empty", title };
          if (p.checkOrder !== undefined) tally(p);
          return { kind, title, figure: parseLeaf(p), toolbar: true };
        }
        case "LineChart":
        case "BarChart":
        case "Table":
          return { title, ...display(kind, p, spend) };
        default:
          return { title, ...control(kind, props, p, local, content) };
      }
    }
    return {
      nodes: group(nodes),
      change(target, value) {
        if (!Object.hasOwn(local, target) || !isCell(value)) return null;
        return render({ ...local, [target]: value }, bindings, nodes, parseLeaf);
      },
    };
  } catch {
    return null;
  }
}

export function parse(data: RecordData, parseLeaf: Leaf): Model | null {
  const { state = {}, bindings = [], nodes } = data;
  if (
    data.version !== 1 ||
    !isRecord(state) ||
    !Array.isArray(bindings) ||
    !Array.isArray(nodes) ||
    !nodes.length
  )
    return null;
  try {
    checkTree(data);
    check(Object.values(state).every(isCell) && Object.keys(state).length + bindings.length <= 64);
  } catch {
    return null;
  }
  const initial = render(state, bindings, nodes, parseLeaf);
  if (!initial) return null;
  return {
    family: "ui",
    initial,
    resume(edits) {
      if (!edits.size) return initial;
      // Only user edits cross revisions. Newly declared state and untouched
      // defaults come from this snapshot. Resolve all dependent bindings once.
      const local = { ...state };
      for (const [key, value] of edits) {
        if (Object.hasOwn(state, key)) local[key] = value;
      }
      const combined = render(local, bindings, nodes, parseLeaf);
      if (combined || edits.size === 1) return combined ?? initial;

      // A newly arrived calculation may reject just one control. Preserve
      // independent edits in the same stable order as the terminal.
      let frame = initial;
      const keys = Object.keys(state);
      keys.sort();
      for (const key of keys) {
        if (edits.has(key)) frame = frame.change(key, edits.get(key)!) ?? frame;
      }
      return frame;
    },
  };
}
