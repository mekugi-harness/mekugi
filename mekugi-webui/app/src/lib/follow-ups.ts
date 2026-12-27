import { endsInFence } from "./markdown";
import type { Entry, FollowUpActions } from "./protocol";

const entities: Record<string, string> = {
  amp: "&",
  lt: "<",
  gt: ">",
  quot: '"',
  apos: "'",
};

function plain(value: string): string | undefined {
  // Decode only XML characters, never HTML, links or nested components.
  const text = value.replace(
    /&(?:(amp|lt|gt|quot|apos|#\d+|#x[\da-fA-F]+);)?/g,
    (_, name?: string) => {
      if (!name) return "\0";
      if (!name.startsWith("#")) return entities[name];
      const code = Number(name.slice(1).replace(/^x/, "0x"));
      return code <= 0x10ffff ? String.fromCodePoint(code) : "\0";
    },
  );
  if (/[\p{Cc}\p{Cs}\p{Bidi_Control}\p{Zl}\p{Zp}\uFFFE\uFFFF]/u.test(text)) return;
  return text.trim() || undefined;
}

function actions(body: string): FollowUpActions | undefined {
  const items: FollowUpActions["actions"] = [];
  const action = /\s*<action>([^<]*)<\/action>\s*/y;
  while (action.lastIndex < body.length) {
    const match = action.exec(body);
    if (!match || items.length === 3 || match[1].includes("]]>")) return;
    const label = plain(match[1]);
    if (!label || Array.from(label).length > 80) return;
    items.push({ label, query: label });
  }
  if (items.length) return { actions: items };
}

function elicitations(body: string): FollowUpActions | undefined {
  const group = /^<ElicitationsGroup(?:\s+message="([^"<]*)")?\s*>\s*/.exec(body);
  if (!group) return;
  const message = group[1] && plain(group[1]);
  if (group[1] && !message) return;
  const items: FollowUpActions["actions"] = [];
  const choice = /<Elicitation\s+(label|query)="([^"<]*)"\s+(label|query)="([^"<]*)"\s*\/>\s*/y;
  choice.lastIndex = group[0].length;
  while (choice.lastIndex < body.length) {
    const match = choice.exec(body);
    if (!match || match[1] === match[3]) return;
    const label = plain(match[1] === "label" ? match[2] : match[4]);
    const query = plain(match[1] === "query" ? match[2] : match[4]);
    if (!label || !query) return;
    items.push({ label, query });
  }
  if (items.length) return { message, actions: items };
}

// The raw item remains authoritative for completion. On append, only scan
// the new chunk and the overlap where a split opening tag could begin.
const nativeOpen = "<follow_up_actions>";
const geminiOpen = "<ElicitationsGroup";
const overlap = Math.max(nativeOpen.length, geminiOpen.length);

export function appendReply(previous: { text: string; scanFrom?: number }, chunk: string) {
  const text = previous.text + chunk;
  const from = previous.scanFrom ?? 0;
  const start = text.slice(from).search(/\n(?:<follow_up_actions>|<ElicitationsGroup)/);
  return {
    text,
    scanFrom: start < 0 ? Math.max(0, text.length - overlap) : from + start,
  };
}

export function streamingProse(text: string, gemini = false, from = 0): string {
  const tag = gemini ? geminiOpen : nativeOpen;
  if (gemini && text.startsWith(tag)) return "";
  const start = text.indexOf("\n" + tag, from);
  if (start >= 0) return text.slice(0, start);
  const tail = text.slice(-overlap);
  const line = tail.lastIndexOf("\n") + 1;
  if ((line || (gemini && text.length === tail.length)) && tag.startsWith(tail.slice(line))) {
    return text.slice(0, text.length - tail.length + line);
  }
  return text;
}

export function replyContent(
  text: string,
  provider: "mekugi" | "agy" | "gemini",
): Pick<Entry, "text" | "followUps"> {
  const gemini = provider === "gemini";
  const open = gemini ? geminiOpen : nativeOpen;
  const close = gemini ? "</ElicitationsGroup>" : "</follow_up_actions>";
  const end = text.trimEnd();
  if (!end.endsWith(close)) return { text };
  const start = end.lastIndexOf(open);
  if (start < 0 || (start > 0 && end[start - 1] !== "\n")) return { text };
  const prose = end.slice(0, start).trimEnd();
  if ((!gemini && !prose) || prose.startsWith(open) || prose.includes("\n" + open)) return { text };
  if ((prose.includes("```") || prose.includes("~~~")) && endsInFence(end)) return { text };
  const followUps = gemini
    ? elicitations(end.slice(start, -close.length))
    : actions(end.slice(start + open.length, -close.length));
  return followUps ? { text: prose, followUps } : { text };
}
