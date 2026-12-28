export type ProviderToolEvent = {
  callId: string;
  toolName: string;
  args?: Record<string, unknown>;
  output?: string;
  status: "pending" | "in_progress" | "completed" | "failed";
};

export type ProviderConfirmationOption = {
  id: string;
  label: string;
  replyText: string;
  kind: "allow_once" | "reject_once";
};

export type ProviderConfirmation = {
  cardUrl: string;
  appName: string;
  title: string;
  details?: string;
  options: ProviderConfirmationOption[];
};

export type ProviderEvent =
  | { type: "append" | "replace"; text: string; candidateId?: string }
  | { type: "thought"; text: string }
  | { type: "tool"; tool: ProviderToolEvent }
  | { type: "confirmation"; confirmation: ProviderConfirmation }
  | { type: "continuation"; continuation: string }
  | { type: "done"; continuation: string };

export type ProviderMention = {
  id: string;
  name: string;
  category?: string;
};

// Construction binds exactly one provider account. A send receives a new
// message and the preceding provider continuation, never stored transcript text.
export type Provider = {
  stream(
    input: string,
    continuation: string | null,
    options?: { modelMode?: number; mentions?: ProviderMention[]; signal?: AbortSignal },
  ): AsyncIterable<ProviderEvent>;
};

export class StaleContinuation extends Error {}

export const fixture: Provider = {
  async *stream(input, continuation) {
    if (continuation && !continuation.startsWith("fixture:")) throw new StaleContinuation();
    yield { type: "append", text: "Drafting a reply…" };
    await Bun.sleep(250);
    yield { type: "replace", text: continuation ? "**Fixture follow-up**" : "**Fixture reply**" };
    await Bun.sleep(250);
    yield { type: "append", text: "\n\nYou wrote:\n\n" + input };
    yield { type: "done", continuation: "fixture:" + crypto.randomUUID() };
  },
};
