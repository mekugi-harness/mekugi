type Step = {
  title: string;
  text?: string;
  code?: string;
  diagnostic?: string;
  tone?: "neutral" | "info" | "success" | "warning" | "error";
};

export type Model = { family: "steps"; items: Step[] };

function valid(value: unknown, limit: number): value is string {
  return typeof value === "string" && value.trim() !== "" && [...value].length <= limit;
}

function isStep(item: unknown): item is Step {
  if (!item || typeof item !== "object" || !("title" in item) || !valid(item.title, 200))
    return false;
  if (!("text" in item || "code" in item)) return false;
  for (const [key, value] of Object.entries(item)) {
    switch (key) {
      case "title":
        break;
      case "code":
        if (!valid(value, 2048)) return false;
        break;
      case "text":
        if (!valid(value, 2000)) return false;
        break;
      case "diagnostic":
        if (!valid(value, 500)) return false;
        break;
      case "tone":
        if (
          typeof value !== "string" ||
          !["neutral", "info", "success", "warning", "error"].includes(value)
        )
          return false;
        break;
      default:
        return false;
    }
  }
  return true;
}

export function parse({ items }: Record<string, unknown>): Model | null {
  if (!Array.isArray(items) || !items.length || items.length > 16 || !items.every(isStep))
    return null;
  return { family: "steps", items };
}
