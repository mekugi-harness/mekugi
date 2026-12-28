<script lang="ts">
  import type { AcpStreamAdapter } from "./acp-stream.svelte";
  import type { AcpQueuedMessage } from "./acp-transport";
  import AgentName from "./AgentName.svelte";
  import { followBottom } from "./follow-bottom";
  import AssistantMarkdown from "./AssistantMarkdown.svelte";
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
  <div class="thread-column pt-2">
    {#if error}
      <Alert class="mb-2">{error}</Alert>
    {/if}
    {#if answer?.exchanges.length}
      {@const retry = answer.busy && !answer.error && answer.retryNotice}
      <section class="mb-2 rounded-float bg-raised px-4 pt-3 pb-3.5" aria-label="Side answer">
        <header class="mb-2.5 flex items-center gap-2 text-small text-muted">
          <span
            class={[
              "inline-flex items-center gap-1.5 rounded-chip px-1.5 py-0.5 font-mono text-tiny font-medium",
              answer.error
                ? "bg-negative-tint text-negative-ink"
                : "bg-accent-tint text-accent-ink",
            ]}
          >
            {#if answer.busy && !answer.error && !answer.closing}
              <span
                aria-hidden="true"
                class={[
                  "size-1.5 rounded-full motion-safe:animate-pulse",
                  retry ? "bg-working" : "bg-accent",
                ]}
              ></span>
            {/if}
            /btw
          </span>
          <h2 class="font-medium">By the way</h2>
          {#if answer.exchanges.length > 1}
            <span class="tabular-nums">· {answer.exchanges.length} turns</span>
          {/if}
          {#if answer.closing}
            <span role="status">Closing…</span>
          {:else if answer.busy && !retry && !answer.error}
            <span class="sr-only" role="status">Answering…</span>
          {/if}
          <Button
            variant="quiet"
            size="sm"
            icon="close"
            label="Close answer"
            class="ml-auto max-sm:min-h-11"
            disabled={answer.closing || semantic.connection !== "open"}
            onclick={() => void answer.close()}
          />
        </header>
        {#key answer}
          <div
            class="max-h-[24dvh] overflow-y-auto overscroll-contain scroll-py-1"
            use:followBottom
          >
            <div>
              {#each answer.exchanges as exchange, i (exchange.id)}
                {@const latest = i === answer.exchanges.length - 1}
                {@const messages = [...exchange.messages].filter(
                  ([id, text]) => text.trim() || exchange.ui?.has(id),
                )}
                <article
                  class="grid grid-cols-[1rem_minmax(0,1fr)] gap-x-2 gap-y-1.5 not-first:mt-3 not-first:border-t not-first:border-rule not-first:pt-3"
                >
                  <span
                    aria-hidden="true"
                    class="text-center font-mono text-small leading-[1.375rem] font-semibold text-accent-ink select-none"
                    >❯</span
                  >
                  <Markdown quiet text={exchange.question} />
                  {#if messages.length || (latest && (answer.busy || answer.error))}
                    <span
                      aria-hidden="true"
                      class={[
                        "my-0.5 w-0.5 justify-self-center rounded-full",
                        latest && answer.error
                          ? "bg-negative"
                          : latest && retry
                            ? "bg-working/65"
                            : "bg-accent/52",
                      ]}
                    ></span>
                    <div class="grid min-w-0 gap-1.5 wrap-anywhere">
                      {#each messages as [id, text] (id)}
                        <div
                          class="side-message relative min-w-0 pr-9 max-sm:pr-13 pointer-coarse:pr-13"
                        >
                          <AssistantMarkdown {text} itemId={id} ui={exchange.ui?.get(id)} />
                          {#if text}<ResponseCopy {text} variant="inline" />{/if}
                        </div>
                      {/each}
                      {#if latest}
                        {#if answer.error}
                          <p class="text-sm text-negative" role="alert">{answer.error}</p>
                        {:else if answer.busy}
                          {#if !messages.length}
                            <div class="grid gap-2 py-1" aria-hidden="true">
                              <span class="h-3 w-4/5 rounded-chip bg-active"></span>
                              <span class="h-3 w-1/2 rounded-chip bg-active"></span>
                            </div>
                          {/if}
                          {#if retry && !answer.closing}
                            <p class="text-small text-working-ink" role="status">{retry}</p>
                          {/if}
                        {/if}
                      {/if}
                    </div>
                  {/if}
                </article>
              {/each}
            </div>
          </div>
        {/key}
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

<style>
  .side-message > :global(button) {
    position: absolute;
    top: 0;
    right: 0;
    max-height: 100%;
  }

  @media (hover: hover) {
    .side-message:not(:hover) > :global(button:not(:focus-visible)) {
      opacity: 0;
    }
  }
</style>
