export type Source = { label: string; url: string };

export function parseSources(value: unknown): Source[] | null {
  if (value === undefined) return [];
  if (!Array.isArray(value) || value.length > 8) return null;
  const sources: Source[] = [];
  for (const item of value) {
    if (
      typeof item?.label !== "string" ||
      !item.label.trim() ||
      [...item.label].length > 100 ||
      typeof item.url !== "string" ||
      item.url.length > 2048
    )
      return null;
    try {
      const url = new URL(item.url);
      if (
        url.protocol !== "https:" ||
        !url.hostname ||
        url.username ||
        url.password ||
        url.href !== item.url
      )
        return null;
      sources.push({ label: item.label, url: item.url });
    } catch {
      return null;
    }
  }
  return sources;
}
