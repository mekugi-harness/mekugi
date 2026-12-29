export type UiHostAction =
  | { kind: "open_change"; changeId: string }
  | { kind: "open_file"; path: string; line?: number }
  | { kind: "reference"; text: string }
  | { kind: "draft_prompt"; text: string }
  | { kind: "submit_choice"; questionId?: string; value: string };

export type UiHostActionHandler = (action: UiHostAction) => void;

export const uiHostActions = Symbol("uiHostActions");
