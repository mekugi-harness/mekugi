import { selectionAppendix } from "./attachments";
import type {
  QuestionOption,
  QuestionReplyAnchorItem,
  ToolRequestUserInputOption,
  UserInput,
} from "./protocol";

export type QuestionReply = { id: string } & (
  | { choice: number; note?: string }
  | { other: string }
  | { skipped: true }
);

const open = "<question_answers>";
const close = "</question_answers>";
const legacyOpen = "<send_user_message_question_reply>";
const legacyClose = "</send_user_message_question_reply>";
const ideContext = "# Context from my IDE setup:\n";
const ideRequest = "\n## My request for Codex:\n";

export type LegacyQuestionReply = {
  itemId: string;
  index: number;
  question?: string;
  other: string;
};
export type StoredQuestionReply = QuestionReply | LegacyQuestionReply;

export function questionReplyText(answers: QuestionReply[]): string {
  return `${open}${JSON.stringify(answers)}${close}`;
}

export function questionReplySummary(answers: StoredQuestionReply[]): string {
  const parts = answers.map((answer) => {
    if (!("id" in answer))
      return answer.question ? `${answer.question} ${answer.other}` : answer.other;
    if ("choice" in answer)
      return `${answer.id}: Option ${answer.choice}${answer.note ? `: ${answer.note}` : ""}`;
    return `${answer.id}: ${"skipped" in answer ? "Skipped" : answer.other}`;
  });
  return `Question answer: ${parts.join("; ")}`;
}

function compactInline(text: string, maxChars: number): string {
  const single = text.replace(/\s+/g, " ").trim();
  if (single.length <= maxChars) return single;
  return single.slice(0, Math.max(1, maxChars - 1)).trimEnd() + "…";
}

export function questionReplyAnchorLabel(question: string, header?: string): string {
  const preferred = header?.trim();
  if (preferred) return compactInline(preferred, 48);
  return compactInline(question, 48);
}

export function questionReplyAnchorText(items: QuestionReplyAnchorItem[]): string {
  const parts = items.map((item) => {
    const answer = item.skipped
      ? "Skipped"
      : item.answer
        ? compactInline(item.answer, 72)
        : "Answered";
    return item.label ? item.label + ": " + answer : answer;
  });
  if (items.length <= 1) return parts[0] ?? "";
  return items.length + " questions · " + parts.join(" · ");
}

function isReply(value: unknown): value is QuestionReply {
  if (!value || typeof value !== "object" || !("id" in value) || typeof value.id !== "string")
    return false;
  if (!/^q[1-9]\d*$/.test(value.id)) return false;
  if ("choice" in value) {
    return (
      typeof value.choice === "number" &&
      Number.isSafeInteger(value.choice) &&
      value.choice > 0 &&
      ("note" in value ? typeof value.note === "string" : true) &&
      Object.keys(value).every((key) => key === "id" || key === "choice" || key === "note")
    );
  }
  return (
    Object.keys(value).length === 2 &&
    (("other" in value && typeof value.other === "string" && value.other.trim() !== "") ||
      ("skipped" in value && value.skipped === true))
  );
}

function legacyReplies(value: unknown): StoredQuestionReply[] | undefined {
  const replies: LegacyQuestionReply[] = [];
  const entries: unknown[] = Array.isArray(value) ? value : [value];
  for (const reply of entries) {
    if (
      !reply ||
      typeof reply !== "object" ||
      !("questionItemId" in reply) ||
      typeof reply.questionItemId !== "string" ||
      !("answer" in reply) ||
      typeof reply.answer !== "string"
    )
      return;
    // Older Mekugi terminals used this tuple instead of the native qN ID.
    const key: unknown = JSON.parse(reply.questionItemId);
    if (!Array.isArray(key) || key.length !== 3 || key[0] !== "request_user_input_async") return;
    const [, itemId, index] = key;
    if (typeof itemId !== "string" || !Number.isSafeInteger(index) || index < 0) return;
    const question =
      "question" in reply && typeof reply.question === "string" ? reply.question : undefined;
    replies.push({ itemId, index, question, other: reply.answer });
  }
  if (replies.length) return replies;
}

export function readQuestionReplies(content: UserInput[]): StoredQuestionReply[] | undefined {
  let text = content[0]?.type === "text" ? content[0].text.trimStart() : "";
  const fromIDE = text.startsWith(ideContext);
  if (!fromIDE && !text.startsWith(open) && !text.startsWith(legacyOpen)) return;

  // Terminal submissions send selections separately; replay can append them
  // to the same text part. Drop the appendix before finding the IDE boundary.
  const appendix = text.indexOf(close + selectionAppendix);
  if (appendix >= 0) text = text.slice(0, appendix + close.length);
  if (fromIDE) {
    const request = text.lastIndexOf(ideRequest);
    if (request < 0) return;
    text = text.slice(request + ideRequest.length).trimStart();
  }
  text = text.trimEnd();
  const current = text.startsWith(open) && text.endsWith(close);
  const legacy = text.startsWith(legacyOpen) && text.endsWith(legacyClose);
  if (!current && !legacy) return;
  if (
    content
      .slice(1)
      .some(
        (input) =>
          input.type !== "image" &&
          input.type !== "localImage" &&
          !(input.type === "text" && input.text.startsWith(selectionAppendix)),
      )
  )
    return;
  try {
    if (legacy)
      return legacyReplies(JSON.parse(text.slice(legacyOpen.length, -legacyClose.length)));
    const value: unknown = JSON.parse(text.slice(open.length, -close.length));
    if (!Array.isArray(value) || !value.length || !value.every(isReply)) return;
    if (new Set(value.map((reply) => reply.id)).size === value.length) return value;
  } catch {
    return undefined;
  }
}

export function questionOptions(
  options: ToolRequestUserInputOption[] | null,
): QuestionOption[] | undefined {
  return options?.map(({ label, description, preview, recommended }) => ({
    label,
    description: description ?? undefined,
    preview: preview ?? undefined,
    recommended,
  }));
}
