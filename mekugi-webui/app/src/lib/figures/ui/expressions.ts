import { isCell, isRecord } from "../shared/model";

export function check(ok: unknown): asserts ok {
  if (!ok) throw new Error("Invalid interactive view");
}

export function number(value: unknown): number {
  check(typeof value === "number" && Number.isFinite(value));
  return value;
}

// Bound all branches, even those not taken on the initial frame.
export function checkTree(value: unknown, depth = 0, collection = false) {
  check(depth <= 64);
  if (isCell(value)) return;
  if (Array.isArray(value)) {
    check(value.length <= 256);
    for (const item of value) checkTree(item, depth + 1, collection);
    return;
  }
  check(isRecord(value));
  const nested = value.op === "filter" || value.op === "map";
  check(!(collection && nested));
  for (const child of Object.values(value)) checkTree(child, depth + 1, collection || nested);
}

function binary(op: string, a: unknown, b: unknown) {
  if (op === "get") {
    if (Array.isArray(a)) {
      if (b === "length") return a.length;
      check(typeof b === "number" && Number.isInteger(b) && Object.hasOwn(a, b));
      return a[b];
    }
    check(isRecord(a) && typeof b === "string" && Object.hasOwn(a, b));
    return a[b];
  }
  check(isCell(a) && isCell(b));
  if (op === "===") return a === b;
  if (op === "!==") return a !== b;
  if (op === "+" && (typeof a === "string" || typeof b === "string")) return String(a) + String(b);
  const x = number(a),
    y = number(b);
  switch (op) {
    case "min":
      return Math.min(x, y);
    case "max":
      return Math.max(x, y);
    case "+":
      return x + y;
    case "-":
      return x - y;
    case "*":
      return x * y;
    case "/":
      return number(x / y);
    case "%":
      return number(x % y);
    case "**":
      return number(x ** y);
    case ">":
      return x > y;
    case "<":
      return x < y;
    case ">=":
      return x >= y;
    case "<=":
      return x <= y;
    default:
      throw new Error("Unknown expression");
  }
}

export type Row = { name: string; item: unknown };

// A frame only has access to its declared scalars, previous bindings and
// the current row. Charge the expanded results too: a short chain of maps
// or string additions must not grow exponentially through references.
export function evaluator(state: Record<string, unknown>, bindings: unknown[]) {
  const values = new Map(Object.entries(state));
  // Keep source positions through chained filters and maps. Row values can
  // change with state and need not be unique, so they cannot serve as keys.
  const origins = new WeakMap<unknown[], number[]>();
  const rowIndex = (rows: unknown[], i: number) => origins.get(rows)?.[i] ?? i;
  let work = 32768;
  let space = 512 * 1024;

  function spend(cost: number) {
    space -= cost;
    check(space >= 0);
  }

  function charge(value: unknown, depth = 0) {
    spend(8);
    check(depth <= 32);
    if (typeof value === "string") spend(value.length);
    else if (Array.isArray(value)) {
      for (const item of value) charge(item, depth + 1);
    } else if (isRecord(value)) {
      for (const [key, child] of Object.entries(value)) {
        spend(key.length);
        charge(child, depth + 1);
      }
    }
  }

  function read(expr: unknown, row?: Row): unknown {
    check(--work >= 0);
    if (isCell(expr)) return expr;
    const arg = (value: unknown): unknown => read(value, row);
    if (Array.isArray(expr)) return expr.map(arg);
    check(isRecord(expr));
    if (Object.hasOwn(expr, "ref")) {
      const { ref } = expr;
      check(typeof ref === "string" && Object.keys(expr).length === 1);
      if (ref === row?.name) return row.item;
      check(values.has(ref));
      return values.get(ref);
    }
    if (!Object.hasOwn(expr, "op"))
      return Object.fromEntries(Object.entries(expr).map(([key, value]) => [key, arg(value)]));
    const { op, args } = expr;
    check(typeof op === "string" && Array.isArray(args) && Object.keys(expr).length === 2);
    const many = op === "filter" || op === "map";
    const unary =
      op === "!" ||
      op === "abs" ||
      op === "round" ||
      op === "floor" ||
      op === "ceil" ||
      op === "trunc" ||
      op === "sqrt";
    check(args.length === (unary ? 1 : many || op === "?:" ? 3 : 2));
    const a = arg(args[0]);
    if (many) {
      const [, name, body] = args;
      // The compiler maps each repeated bar series to its per-value signs.
      check(!row || (row.name === "#row" && op === "map" && name === "#n"));
      check(Array.isArray(a) && typeof name === "string" && name);
      const each = (item: unknown) => read(body, { name, item });
      if (op === "map") {
        const mapped = a.map(each);
        const ids = origins.get(a);
        if (ids) origins.set(mapped, ids);
        return mapped;
      }
      const ids: number[] = [];
      const filtered = a.filter((item, i) => {
        if (!each(item)) return false;
        ids.push(rowIndex(a, i));
        return true;
      });
      origins.set(filtered, ids);
      return filtered;
    }
    if (op === "!") return !a;
    if (unary) {
      const x = number(a);
      const result =
        op === "abs"
          ? Math.abs(x)
          : op === "round"
            ? Math.round(x)
            : op === "floor"
              ? Math.floor(x)
              : op === "ceil"
                ? Math.ceil(x)
                : op === "trunc"
                  ? Math.trunc(x)
                  : Math.sqrt(x);
      return number(result);
    }
    if (op === "?:") return arg(a ? args[1] : args[2]);
    if (op === "&&") return a && arg(args[1]);
    if (op === "||") return a || arg(args[1]);
    const result = binary(op, a, arg(args[1]));
    if (op === "+" && typeof result === "string") charge(result);
    check(typeof result !== "number" || Number.isFinite(result));
    return result;
  }

  function resolve(expr: unknown, row?: Row) {
    const value = read(expr, row);
    charge(value);
    return value;
  }
  for (const pair of bindings) {
    check(Array.isArray(pair) && pair.length === 2);
    const [name, expr] = pair;
    check(typeof name === "string" && name && !values.has(name));
    values.set(name, resolve(expr));
  }
  return { resolve, spend, rowIndex };
}
