import type { ParsedFigure } from "../../figure";

type Block = { kind: "heading" | "text"; text: string } | { kind: "figure"; figure: ParsedFigure };
export type Model = { family: "report"; blocks: Block[] };

export function parse(
  data: Record<string, unknown>,
  parseLeaf: (data: Record<string, unknown>) => ParsedFigure,
): Model | null {
  if (!Array.isArray(data.blocks) || !data.blocks.length || data.blocks.length > 12) return null;
  const blocks: Block[] = [];
  let figures = 0;
  for (const child of data.blocks) {
    const valid =
      child && typeof child === "object" && !Array.isArray(child) && !("version" in child);
    if (child?.type === "heading" || child?.type === "text") {
      if (
        valid &&
        typeof child.text === "string" &&
        child.text.trim() &&
        [...child.text].length <= 2000
      ) {
        blocks.push({ kind: child.type, text: child.text });
        continue;
      }
    } else {
      if (++figures > 8) return null;
      if (valid && child.type !== "report" && typeof child.type === "string") {
        blocks.push({ kind: "figure", figure: parseLeaf({ ...child, version: 1 }) });
        continue;
      }
    }
    blocks.push({ kind: "figure", figure: { kind: "fallback", message: "Invalid report block" } });
  }
  return { family: "report", blocks };
}
