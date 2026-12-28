import type { AgentUiSnapshot } from "@codex-protocol/v2/AgentUiSnapshot";
import { patchUi } from "./figures/ui/patch";
import type { Machine } from "./hub.svelte";
import type {
  ServerNotification,
  ThreadForkResponse,
  ThreadResumeResponse,
  TurnStartResponse,
  UserInput,
} from "./protocol";
import { errorText } from "./transport";

type Exchange = {
  id: number;
  question: string;
  messages: Map<string, string>;
  ui?: Map<string, AgentUiSnapshot>;
};

// One private answer-only fork of Main, shared by follow-up questions in the dock.
export class SideAnswer {
  exchanges = $state.raw<Exchange[]>([]);
  busy = $state(false);
  closing = $state(false);
  error = $state<string>();
  retryNotice = $state<string>();
  #fork?: Promise<ThreadForkResponse>;
  #thread?: string;
  #turn?: string;
  #listen?: () => void;
  #resume?: AbortController;
  #main: string;
  #machine: Machine;
  #nextExchangeId = 0;

  constructor(machine: Machine, main: string) {
    this.#machine = machine;
    this.#main = main;
  }

  async ask(question: string, input: UserInput[]): Promise<string | undefined> {
    if (this.busy || this.closing) return "Wait for the current side answer or close it.";
    this.busy = true;
    this.error = undefined;
    this.#turn = undefined;
    const previous = this.exchanges;
    this.exchanges = [...previous, { id: this.#nextExchangeId++, question, messages: new Map() }];
    try {
      if (!this.#thread) {
        this.#fork = this.#machine.request<ThreadForkResponse>("thread/fork", {
          threadId: this.#main,
          threadSource: "mekugi_btw",
          excludeTurns: true,
          sandbox: "read-only",
          approvalPolicy: "never",
        });
        const { thread } = await this.#fork;
        this.#thread = thread.id;
        if (this.closing) return undefined;
      }
      const off = this.#machine.onNotification((event) => this.#observe(event));
      const offOpen = this.#machine.onOpen(() => {
        this.#resume?.abort();
        void this.#restore();
      });
      this.#listen = () => {
        off();
        offOpen();
      };
      const { turn } = await this.#machine.request<TurnStartResponse>("turn/start", {
        threadId: this.#thread,
        input,
        environments: [],
      });
      if (this.busy) this.#turn = turn.id;
    } catch (error) {
      this.exchanges = previous;
      this.#settle();
      return errorText(error, true);
    } finally {
      this.#fork = undefined;
    }
    return undefined;
  }

  async close(): Promise<void> {
    if (this.closing) return;
    this.closing = true;
    try {
      const threadId = this.#thread ?? (await this.#fork)?.thread.id;
      if (!threadId) return;
      await this.#machine.request("thread/delete", { threadId });
      this.#thread = undefined;
      this.#settle();
      this.exchanges = [];
      this.error = undefined;
    } catch (error) {
      if (this.busy && !this.#turn && !this.#listen) this.#settle();
      this.error = errorText(error, true);
    } finally {
      this.closing = false;
    }
  }

  async #restore() {
    const turnId = this.#turn;
    if (!turnId || !this.#thread || (this.#resume && !this.#resume.signal.aborted)) return;
    const current = this.exchanges.at(-1);
    if (!current) return;
    const request = (this.#resume = new AbortController());
    try {
      const response = await this.#machine.request<ThreadResumeResponse>(
        "thread/resume",
        {
          threadId: this.#thread,
          excludeTurns: true,
          initialTurnsPage: { sortDirection: "desc", limit: 1, itemsView: "full" },
        },
        { signal: request.signal },
      );
      if (request.signal.aborted || current !== this.exchanges.at(-1)) return;
      const turns = response.initialTurnsPage?.data ?? response.thread.turns;
      const turn = turns.find((candidate) => candidate.id === turnId);
      if (!turn) return;
      const messages = new Map<string, string>();
      const ui = new Map<string, AgentUiSnapshot>();
      for (const item of turn.items) {
        if (item.type !== "agentMessage") continue;
        messages.set(item.id, item.text);
        if (item.ui) ui.set(item.id, item.ui);
      }
      this.exchanges = [...this.exchanges.slice(0, -1), { ...current, messages, ui }];
      if (turn.status !== "inProgress") {
        this.error = turn.error?.message;
        this.#settle();
      }
    } catch (error) {
      if (!request.signal.aborted && current === this.exchanges.at(-1))
        this.error = errorText(error);
    } finally {
      if (this.#resume === request) this.#resume = undefined;
    }
  }

  #settle() {
    this.#resume?.abort();
    this.#resume = undefined;
    const current = this.exchanges.at(-1);
    if (current?.ui?.size)
      this.exchanges = [...this.exchanges.slice(0, -1), { ...current, ui: undefined }];
    this.#listen?.();
    this.#listen = undefined;
    this.#turn = undefined;
    this.busy = false;
    this.retryNotice = undefined;
  }

  #observe(event: ServerNotification) {
    switch (event.method) {
      case "turn/started":
        if (event.params.threadId === this.#thread) this.#turn = event.params.turn.id;
        break;
      case "error": {
        const { threadId, turnId, error, willRetry } = event.params;
        if (threadId === this.#thread && turnId === this.#turn) {
          this.retryNotice = willRetry ? error.message : undefined;
        }
        break;
      }
      case "item/started":
      case "item/agentMessage/delta":
      case "item/completed": {
        const { params } = event;
        if (params.threadId !== this.#thread || params.turnId !== this.#turn) return;
        const current = this.exchanges.at(-1);
        if (!current) return;
        const item = event.method === "item/agentMessage/delta" ? undefined : event.params.item;
        if (item && item.type !== "agentMessage") {
          if (event.method === "item/started" && item.type === "reasoning")
            this.retryNotice = undefined;
          return;
        }
        const messages = new Map(current.messages);
        const ui = new Map(current.ui);
        if (event.method === "item/agentMessage/delta") {
          const { itemId, delta } = event.params;
          const previous = ui.get(itemId);
          const tail = patchUi(previous, event.params, () => void this.#restore());
          if (!delta && tail === previous) return;
          messages.set(itemId, (messages.get(itemId) ?? "") + delta);
          if (tail) ui.set(itemId, tail);
          else ui.delete(itemId);
        } else if (item) {
          messages.set(item.id, item.text);
          if (event.method === "item/started" && item.ui) ui.set(item.id, item.ui);
          else ui.delete(item.id);
        }
        this.retryNotice = undefined;
        this.exchanges = [...this.exchanges.slice(0, -1), { ...current, messages, ui }];
        break;
      }
      case "turn/completed": {
        const { threadId, turn } = event.params;
        if (threadId !== this.#thread || turn.id !== this.#turn) return;
        this.error =
          turn.status === "failed" ? (turn.error?.message ?? "Side answer failed.") : undefined;
        this.#settle();
        break;
      }
    }
  }
}
