import { parseSources, type Source } from "../shared/model";

type Card = {
  title: string;
  headline?: string;
  badge?: string;
  description?: string;
  metadata?: string[];
  facts?: { label: string; value: string }[];
  thumbnail?: { data: string; alt: string };
  links?: Source[];
};
export type Model = { family: "cards"; layout: "list" | "compare" | "profile"; items: Card[] };

function text(value: unknown, max: number): value is string {
  return typeof value === "string" && !!value.trim() && [...value].length <= max;
}

function validCard(item: Card): boolean {
  if (!text(item?.title, 200)) return false;
  if (item.headline !== undefined && !text(item.headline, 100)) return false;
  if (item.badge !== undefined && !text(item.badge, 100)) return false;
  if (item.description !== undefined && !text(item.description, 1000)) return false;
  if (
    item.metadata !== undefined &&
    (!Array.isArray(item.metadata) ||
      item.metadata.length > 6 ||
      !item.metadata.every((entry) => text(entry, 200)))
  )
    return false;
  if (
    item.facts !== undefined &&
    (!Array.isArray(item.facts) ||
      item.facts.length > 8 ||
      !item.facts.every((fact) => text(fact?.label, 100) && text(fact.value, 1000)))
  )
    return false;
  const links = parseSources(item.links);
  return !!links && links.length <= 4;
}

export function parse({ layout = "auto", items }: Record<string, unknown>): Model | null {
  if (!Array.isArray(items) || !items.length || items.length > 16 || !items.every(validCard))
    return null;
  let count = 0,
    bytes = 0;
  for (const { thumbnail } of items) {
    if (thumbnail === undefined) continue;
    if (
      !text(thumbnail?.alt, 200) ||
      typeof thumbnail.data !== "string" ||
      thumbnail.data.length > 16407 ||
      ++count > 4
    )
      return null;
    const match = /^data:image\/(png|jpeg|webp);base64,([A-Za-z0-9+/]+={0,2})$/.exec(
      thumbnail.data,
    );
    if (!match) return null;
    try {
      const raw = atob(match[2]);
      bytes += raw.length;
      if (raw.length > 12288 || bytes > 36864 || btoa(raw) !== match[2]) return null;
    } catch {
      return null;
    }
  }
  if (layout === "auto")
    layout =
      items.length === 1
        ? "profile"
        : items.length <= 3 && items.every((item) => item.headline)
          ? "compare"
          : "list";
  if (layout !== "profile" && layout !== "compare" && layout !== "list") return null;
  return { family: "cards", layout, items };
}
