<script lang="ts">
  import type { AcpStreamAdapter } from "./acp-stream.svelte";
  import type { AcpQueuedMessage } from "./acp-transport";
  import AgentName from "./AgentName.svelte";
  import { followBottom } from "./follow-bottom";
  import Markdown from "./Markdown.svelte";
  import ProcessCommand from "./ProcessCommand.svelte";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import type { BackgroundTerminal, QueuedSubmission } from "./protocol";
  import { editableRecoveryPart } from "./restored-input";
  import ResponseCopy from "./ResponseCopy.svelte";
  import { semantic } from "./semantic.svelte";
  import { streams, type Stream } from "./stream.svelte";

  let {
    onedit,
    stream: boundStream,
  }: {
    onedit: (source: "queue" | "recovery", id: string) => void;
    stream?: Stream | AcpStreamAdapter;
  } = $props();
  const current = $derived(boundStream ?? streams.current);
  const acpCurrent = $derived("isAcp" in current ? current : undefined);
  const isAcp = $derived(Boolean(acpCurrent));
  const queued = $derived(isAcp ? [] : semantic.queued);
  const acpQueued = $derived(acpCurrent?.queued ?? []);
  const queuedCount = $derived(isAcp ? acpQueued.length : queued.length);
  const error = $derived(isAcp ? undefined : semantic.error);
  const recoveries = $derived(isAcp ? [] : semantic.recoveries);
  const answer = $derived(isAcp ? undefined : semantic.sideAnswer);
  const disabled = $derived(
    isAcp
      ? current.connection !== "open"
      : semantic.connection !== "open" || semantic.pending > 0 || semantic.awaitingHookReview,
  );
  const processes = $derived(current.processes);
  const connected = $derived(
    isAcp ? current.connection === "open" : semantic.connection === "open",
  );
  let processError = $state<string>();
  let stopping = $state.raw(new Set<string>());
  let queueScroller = $state<HTMLDivElement>();
  let queueScrollable = $state(false);

  $effect(() => {
    const node = queueScroller;
    void queuedCount;
    if (!node) {
      queueScrollable = false;
      return;
    }
    const measure = () => {
      queueScrollable = node.scrollHeight > node.clientHeight;
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    if (node.firstElementChild) observer.observe(node.firstElementChild);
    return () => observer.disconnect();
  });

  const preview = (item: QueuedSubmission) =>
    item.input
      .filter(editableRecoveryPart)
      .map((part) => part.text)
      .join(" ")
      .trim() || "Attachments";

  const acpPreview = (item: AcpQueuedMessage) =>
    item.text?.trim() || item.textAttachments?.map((a) => a.name).join(", ") || "Attachments";

  const processKey = ({ threadId, processId, turnId, itemId }: BackgroundTerminal) =>
    JSON.stringify([threadId, processId, turnId, itemId]);

  async function stopProcess(process: BackgroundTerminal) {
    const key = processKey(process);
    stopping = new Set(stopping).add(key);
    processError = undefined;
    try {
      const failure = await current.stopProcess(process);
      if (failure) processError = failure;
    } finally {
      stopping = new Set([...stopping].filter((pending) => pending !== key));
    }
  }
</script>

{#if processes.length || processError || queuedCount || recoveries.length || error || answer?.exchanges.length}
  <div class="mx-auto w-full max-w-column px-6 pt-2 max-sm:px-4">
    {#if error}
      <Alert class="mb-2">{error}</Alert>
    {/if}
    {#if answer?.exchanges.length}
      <section
        class="mb-2 rounded-float bg-raised px-3.5 py-2.5 shadow-xs"
        aria-label="Side answer"
      >
        <header class="mb-1 flex items-center justify-between">
          <h2 class="text-small font-semibold text-muted">By the way</h2>
          <Button
            variant="quiet"
            size="sm"
            icon="close"
            label="Close answer"
            class="max-sm:min-h-11"
            disabled={answer.closing || semantic.connection !== "open"}
            onclick={() => void answer.close()}
          />
        </header>
        {#key answer}
          <div
            class="max-h-[24dvh] overflow-y-auto overscroll-contain scroll-py-1 p-1 -m-1"
            use:followBottom
          >
            <div class="flex flex-col gap-2">
              {#each answer.exchanges as exchange (exchange.id)}
                <div class="text-muted"><Markdown text={exchange.question} /></div>
                {#each [...exchange.messages] as [id, text] (id)}
                  <div class="group/entry">
                    <Markdown {text} />
                    {#if text.trim()}<ResponseCopy {text} />{/if}
                  </div>
                {/each}
              {/each}
            </div>
          </div>
        {/key}
        {#if answer.error}
          <Alert class="mt-1">{answer.error}</Alert>
        {:else if answer.closing || answer.busy}
          <p class="mt-1 text-small text-muted" role="status">
            {answer.closing ? "Closing…" : (answer.retryNotice ?? "Answering…")}
          </p>
        {/if}
      </section>
    {/if}
    {#if processError}
      <Alert class="mb-2">{processError}</Alert>
    {/if}
    {#if processes.length}
      <section
        class="mb-2 rounded-float bg-raised px-3.5 py-2.5 shadow-xs"
        aria-label="Active processes"
      >
        <h2 class="mb-1 text-small font-semibold text-muted">Active processes</h2>
        <ul class="grid max-h-36 gap-1 overflow-y-auto">
          {#each processes as process (processKey(process))}
            {@const owner = current.roster.agents.find(
              (agent) => agent.thread === process.threadId,
            )}
            {@const canStop = !isAcp || (process.itemId === "stoppable" && !!process.turnId)}
            <li class="flex min-w-0 items-center gap-2">
              <div class="min-w-0 flex-1"><ProcessCommand command={process.command} /></div>
              {#if owner && owner.name !== "/root"}
                <span class="min-w-0 max-w-[30%] truncate text-small text-muted">
                  <AgentName name={owner.name} current="" quiet />
                </span>
              {/if}
              {#if canStop}
                <Button
                  variant="elevated"
                  shape="round"
                  size="sm"
                  disabled={!connected || stopping.has(processKey(process))}
                  label={`Stop ${process.command}`}
                  icon="stop"
                  tooltip
                  onclick={() => void stopProcess(process)}
                />
              {/if}
            </li>
          {/each}
        </ul>
      </section>
    {/if}
    {#if recoveries.length}
      <div
        class="mb-2 grid max-h-[28dvh] gap-2 overflow-y-auto"
        aria-label="Draft recovery"
        role="region"
      >
        {#each recoveries as draft (draft.id)}
          <section
            class="rounded-float bg-raised px-3.5 py-2.5 text-small shadow-xs"
            aria-label="Unsent submission"
          >
            <h2 class="font-medium text-muted">
              {draft.shell !== undefined ? "Unsent shell command" : "Unsent submission"}
            </h2>
            {#if draft.error}<Alert class="my-1">{draft.error}</Alert>{/if}
            <p
              class={[
                "whitespace-pre-wrap wrap-anywhere",
                draft.shell !== undefined && "font-mono",
              ]}
            >
              {draft.shell ??
                (draft.input
                  .filter(editableRecoveryPart)
                  .map((part) => part.text)
                  .join("\n") ||
                  "Attachments")}
            </p>
            <div class="mt-1.5 flex flex-wrap gap-1.5">
              <Button
                size="sm"
                variant="elevated"
                shape="round"
                {disabled}
                icon="compose"
                label="Edit"
                tooltip
                onclick={() => onedit("recovery", draft.id)}
              />
              <Button
                size="sm"
                variant="elevated"
                shape="round"
                {disabled}
                icon="restart"
                label="Retry intact"
                tooltip
                onclick={() => semantic.recover(draft.id, "retry")}
              />
              <Button
                size="sm"
                variant="elevated"
                shape="round"
                disabled={semantic.pending > 0}
                icon="close"
                label="Discard"
                tooltip
                onclick={() => semantic.recover(draft.id, "discard")}
              />
            </div>
          </section>
        {/each}
      </div>
    {/if}
    {#if queuedCount}
      <div class="min-w-0 border-t border-rule pt-2">
        <p class="text-small font-medium text-muted">Queued ({queuedCount})</p>
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard scrolling.) -->
        <div
          bind:this={queueScroller}
          tabindex={queueScrollable ? 0 : undefined}
          role="region"
          aria-label="Queued messages"
          class="mt-1 max-h-36 overflow-y-auto"
        >
          <ul class="grid grid-cols-1 gap-0.5">
            {#if acpCurrent}
              {#each acpQueued as item, i (item.id)}
                {@const summary = acpPreview(item)}
                <li
                  class="flex min-h-9 min-w-0 items-center gap-1 rounded-control px-2 text-body hover:bg-active focus-within:bg-active"
                >
                  <span class="min-w-0 flex-1 truncate" title={summary}>{summary}</span>
                  <Button
                    size="sm"
                    variant="elevated"
                    shape="round"
                    icon="compose"
                    tooltip
                    label={`Edit queued message ${i + 1}`}
                    title="Edit"
                    {disabled}
                    onclick={() => onedit("queue", item.id)}
                  />
                  <Button
                    size="sm"
                    variant="elevated"
                    shape="round"
                    icon="send"
                    tooltip
                    label={`Steer queued message ${i + 1}`}
                    title="Steer"
                    {disabled}
                    onclick={() => void acpCurrent.steerQueued(item.id)}
                  />
                </li>
              {/each}
            {:else}
              {#each queued as item, i (item.id)}
                {@const summary = preview(item)}
                <li
                  class="flex min-h-9 min-w-0 items-center gap-1 rounded-control px-2 text-body hover:bg-active focus-within:bg-active"
                >
                  <span class="min-w-0 flex-1 truncate" title={summary}>{summary}</span>
                  {#if item.kind === "message"}
                    <Button
                      size="sm"
                      variant="elevated"
                      shape="round"
                      icon="compose"
                      tooltip
                      label={`Edit queued message ${i + 1}`}
                      title="Edit"
                      {disabled}
                      onclick={() => onedit("queue", item.id)}
                    />
                    <Button
                      size="sm"
                      variant="elevated"
                      shape="round"
                      icon="send"
                      tooltip
                      label={`Steer queued message ${i + 1}`}
                      title="Steer"
                      disabled={disabled || !streams.current.activeTurnId}
                      onclick={() => {
                        const turn = streams.current.activeTurnId;
                        if (turn) void semantic.steerWaiting(item.id, turn);
                      }}
                    />
                  {/if}
                </li>
              {/each}
            {/if}
          </ul>
        </div>
      </div>
    {/if}
  </div>
{/if}
