<script lang="ts">
  import { preferences } from "./preferences.svelte";
  import ImageIcon from "@lucide/svelte/icons/image";
  import Path from "./Path.svelte";
  import AgentName from "./AgentName.svelte";
  import UserImage from "./UserImage.svelte";
  import Excerpt from "./Excerpt.svelte";
  import { basename, duration, progressText } from "./format";
  import { outputLanguage } from "./highlight";
  import { failed, isUser, reasoningBody } from "./kinds";
  import AssistantMarkdown from "./AssistantMarkdown.svelte";
  import Markdown from "./Markdown.svelte";
  import FigureView from "./FigureView.svelte";
  import { inline, referenceContext } from "./markdown";
  import { observeOverflow } from "./overflow";
  import type { Entry, MessageDelivery, Value } from "./protocol";
  import { streams } from "./stream.svelte";
  import Icon from "./ui/Icon.svelte";
  import Reasoning from "./ui/ai/Reasoning.svelte";
  import PromptBubble from "./PromptBubble.svelte";
  import * as Message from "./ui/message";
  import * as Trace from "./ui/trace";
  import { caret } from "./ui/styles";
  import Tag from "./ui/Tag.svelte";
  import ValueRow from "./ValueRow.svelte";
  import Wait from "./Wait.svelte";

  // owner is the agent whose activity the transcript shows. views are
  // the images an agent viewed in a row, starting with entry; thoughts are its
  // consecutive reasoning entries, likewise.
  let {
    entry,
    delivery,
    activeTurn = false,
    expandThoughts = false,
    owner,
    views,
    thoughts,
    groupWorkdir,
    workspace,
    onload,
    onclip,
    ondetails,
    onchanges,
    hasSavedChange,
    responseCopy,
    onjump,
  }: {
    entry: Entry;
    delivery?: MessageDelivery;
    activeTurn?: boolean;
    expandThoughts?: boolean;
    owner: string;
    views?: Entry[];
    thoughts?: Entry[];
    groupWorkdir?: string;
    workspace?: string;
    onload?: () => unknown;
    onclip?: (clipped?: boolean) => void;
    ondetails?: () => unknown;
    onchanges?: (paths: string[]) => void;
    hasSavedChange?: (paths: string[]) => boolean;
    responseCopy?: string;
    onjump?: (target: { turnId?: string; itemId?: string; seq: number }) => void;
  } = $props();

  const user = $derived(isUser(entry));
  const quietBatch = (value: Value) =>
    value.batchExit &&
    !value.code &&
    !value.codeLines &&
    !value.tailLines &&
    !value.tail?.some((line) => line.trim()) &&
    !value.running &&
    !failed(value) &&
    !value.approval;
  const pending = (value: Value) => quietBatch(value) && value.exitCode == null && !value.duration;
  const first = $derived(entry.values?.[0]);
  // A run of file edits, all a command's effects or all captured on their
  // own, names the programs behind all of them once, above the run; each edit
  // keeps only the programs the others did not share.
  const sourced = (value: Value) =>
    value.kind === "op" &&
    ["Create", "Edit", "Delete", "Move"].includes(value.verb ?? "") &&
    !!value.sources?.length;
  const edits = $derived.by(() => {
    const all = entry.values ?? [];
    const values = [...all];
    const via = new Map<number, { sources: string[]; files: number; effect?: boolean }>();
    for (let i = 0, end = 1; i < all.length; i = end++) {
      while (
        end < all.length &&
        sourced(all[i]) &&
        sourced(all[end]) &&
        !all[end].effect === !all[i].effect
      )
        end++;
      if (end - i < 2) continue;
      const shared = all
        .slice(i, end)
        .map((value) => value.sources!)
        .reduce((common, sources) => common.filter((program) => sources.includes(program)));
      if (!shared.length) continue;
      via.set(i, {
        sources: shared,
        files: all
          .slice(i, end)
          .reduce((n, v) => n + (entry.content && v.hiddenEdits ? v.hiddenEdits : 1), 0),
        effect: all[i].effect,
      });
      for (let j = i; j < end; j++)
        values[j] = {
          ...all[j],
          sources: all[j].sources!.filter((program) => !shared.includes(program)),
        };
    }
    return { values, via };
  });
  const values = $derived(edits.values);
  // Match TUI FoldedEditRun: show up to 10 settled edits inline and fold the rest.
  const visibleEditLimit = 10;
  const expandedEditBatch = 100;
  const isFoldableEdit = (value: Value) =>
    value.kind === "op" &&
    ["Create", "Edit", "Delete", "Move"].includes(value.verb ?? "") &&
    !value.running &&
    !value.pending &&
    !value.approval &&
    !(value.hiddenEdits ?? 0);
  let openFiles = $state<Record<number, boolean>>({});
  let shownFolded = $state<Record<number, number>>({});
  // A single command carries its timing inline unless it has captures.
  const trailingDuration = $derived(values[1]?.effect && !first?.batchExit && first?.duration);
  const rows = $derived.by(() => {
    const out: {
      value: Value;
      index: number;
      hidden?: Value[];
      hiddenCount?: number;
      inlineFold?: boolean;
    }[] = [];
    for (let i = 0; i < values.length;) {
      const value = values[i];
      // A successful batch with no output only needs a time in the
      // final step's status column. Keep captures ahead of their result.
      const previous = out.at(-1);
      if (
        quietBatch(value) &&
        value.exitCode === 0 &&
        previous &&
        !previous.value.batchExit &&
        !previous.value.duration &&
        !values[i + 1]?.effect
      ) {
        previous.value = { ...previous.value, duration: value.duration };
        i++;
        continue;
      }
      const count = value.hiddenEdits ?? 0;
      if (count) {
        out.push({
          value,
          index: i,
          hidden: values.slice(i, i + count),
          hiddenCount: count,
        });
        i += entry.content ? 1 : Math.max(1, count);
        continue;
      }
      if (isFoldableEdit(value)) {
        let end = i + 1;
        while (
          end < values.length &&
          isFoldableEdit(values[end]) &&
          !values[end].effect === !value.effect
        )
          end++;
        const hasExplicitTail = end < values.length && (values[end].hiddenEdits ?? 0) > 0;
        if (!hasExplicitTail && end - i > visibleEditLimit) {
          const foldAt = i + visibleEditLimit;
          for (let j = i; j < foldAt; j++) out.push({ value: values[j], index: j });
          out.push({
            value: values[foldAt],
            index: foldAt,
            hidden: values.slice(foldAt, end),
            hiddenCount: end - foldAt,
            inlineFold: true,
          });
          i = end;
          continue;
        }
        for (let j = i; j < end; j++) out.push({ value: values[j], index: j });
        i = end;
        continue;
      }
      out.push({ value, index: i });
      i++;
    }
    // Render the batch result after captures, retaining its original index
    // so output highlighting still follows the last command step.
    const result = out.findIndex(({ value }) => value.batchExit);
    if (result >= 0 && out[result + 1]?.value.effect) {
      out.push(...out.splice(result, 1));
    }
    return out;
  });
  $effect(() => {
    if (
      entry.content &&
      rows.some(
        ({ value, index, inlineFold }) => !inlineFold && value.hiddenEdits && openFiles[index],
      )
    )
      onload?.();
  });
  const hookFailed = $derived(first !== undefined && failed(first));
  const measureHook = (node: HTMLElement) => {
    const notify = onclip;
    if (!notify) return;
    void first?.label;
    const stop = observeOverflow(node, notify);
    return () => {
      stop();
      notify();
    };
  };
  const traffic = $derived(entry.traffic);
  const body = $derived(first?.body || entry.assignmentText || entry.text || "");
  const replyContext = $derived(first?.summary ? referenceContext(body) : undefined);
  // Incoming replies use their summary or excerpt in the recipient's feed;
  // the displayed agent's own replies remain complete.
  const reply = $derived(traffic?.incoming);
  const toolGrid = $derived([
    "grid grid-cols-[max-content_minmax(0,1fr)_auto] gap-x-2",
    preferences.eventLabels && "max-sm:grid-cols-[minmax(0,1fr)_auto]",
  ]);
  const thought = (ms?: number) => (ms && ms >= 1000 ? `Thought for ${duration(ms)}` : "Thought");
  // Consecutive thoughts fold into one line headed by the latest.
  const reasoning = $derived((thoughts ?? [entry]).flatMap((e) => e.values ?? []));
  const latestThought = $derived(reasoning.at(-1));
  const thinking = $derived.by(() => {
    const ms = reasoning.reduce((sum, value) => sum + (value.thought ?? 0), 0);
    return `${reasoning.length} thoughts${ms >= 1000 ? ` for ${duration(ms)}` : ""}`;
  });
  const prose = $derived(
    entry.kind === "text" ||
      entry.kind === "final" ||
      entry.kind === "message" ||
      entry.kind === "assistant",
  );
  const edges: Record<string, string> = {
    final: "border-l-positive/55",
    interrupted: "border-l-border",
    error: "border-l-negative",
    start: "border-l-border",
    message: "border-l-border",
  };
  const glyphs: Record<string, string> = {
    final: "text-positive",
    interrupted: "text-muted",
    error: "text-negative",
    start: "text-muted",
    message: "text-muted",
  };
  const summary = "flex items-center gap-2 pointer-coarse:min-h-9";
  const compactionRow = "flex min-h-[26px] items-center gap-2 text-small text-warning-ink";
  const compactionLink = `${compactionRow} underline underline-offset-4 max-sm:min-h-11 pointer-coarse:min-h-11`;
  const progress = $derived(
    !!entry.values?.length &&
      entry.values.every(
        (value) => value.kind === "progress" && (value.from || value.waits?.length),
      ),
  );
</script>

{#snippet thoughtRow(value: Value)}
  {@const content = reasoningBody(value.body, value.label)}
  {#if content}
    <Reasoning
      heading={value.live ? undefined : thought(value.thought)}
      hideHeading={!preferences.eventLabels}
      label={value.label}
      running={value.live}
      defaultOpen={expandThoughts}
    >
      <Markdown text={content} quiet />
    </Reasoning>
  {:else}
    <Reasoning
      heading={value.live ? undefined : thought(value.thought)}
      hideHeading={!preferences.eventLabels}
      label={value.label}
      running={value.live}
      defaultOpen={expandThoughts}
    />
  {/if}
{/snippet}
{#snippet liveThoughtContent()}
  {#if latestThought?.live}
    <Markdown text={reasoningBody(latestThought.body, latestThought.label)} quiet />
  {/if}
{/snippet}
{#snippet wait(value: Value)}
  <Wait
    text={value.label || value.body || ""}
    targets={value.waits ?? []}
    timeout={value.waitTimeout}
    reason={value.waitReason}
    {owner}
  />
{/snippet}
{#snippet agentProgress(value: Value)}
  <p
    data-ai-element="agent-progress"
    class="col-span-full flex items-start gap-2 py-[5px] text-small leading-5 text-muted"
  >
    <span class={["flex h-5 flex-none items-center", value.live && "animate-blink"]}
      ><Icon name="agents" size={13} /></span
    >
    <span class="min-w-0">{@render wait(value)}</span>
  </p>
{/snippet}
<!-- The programs behind a run of edits, in the edits' own column. -->
{#snippet via(index: number)}
  {@const group = edits.via.get(index)!}
  <div
    class={[
      "col-span-full grid grid-cols-subgrid items-start py-[5px]",
      group.effect && "ml-3 border-l border-rule pl-3",
    ]}
  >
    <span class="text-small leading-5 font-medium text-muted max-sm:col-span-full">Via</span>
    <span class="col-[2/-1] flex flex-wrap items-baseline gap-1.5 max-sm:col-span-full">
      {#each group.sources as source (source)}<Tag mono>{source}</Tag>{/each}
      <span class="ml-1 text-small text-muted">for all {group.files} files</span>
    </span>
  </div>
{/snippet}

<article
  hidden={entry.kind === "reasoning" && reasoning.length === 0}
  class={[
    "min-w-0",
    user ? "max-w-[85%]" : ["group/entry relative", prose ? "self-center py-1.5" : "py-0.5"],
  ]}
  data-kind={entry.kind}
>
  {#if user}
    <PromptBubble {entry} {delivery} {ondetails} />
  {:else}
    <div class="min-w-0">
      {#if traffic}
        <Message.Root
          data-ai-element="subagent"
          class="border-l-2 py-0.5 pl-3.5 {edges[traffic.kind]}"
        >
          <Message.Content class="gap-0">
            <Message.Header class="mb-1 px-0 font-normal">
              <Trace.Line
                status={traffic.kind === "error" ? "error" : undefined}
                class="flex-wrap items-baseline gap-x-1.5 text-small"
              >
                <Trace.Icon class="size-3.5 {glyphs[traffic.kind]}"
                  >{{ start: "▶", message: "✉", final: "✓", error: "✗", interrupted: "■" }[
                    traffic.kind
                  ]}</Trace.Icon
                >
                {#if traffic.from}<AgentName name={traffic.from} current={owner} />{/if}
                {#if traffic.to}{#if traffic.from}<span class="text-muted">→</span>{/if}
                  <AgentName name={traffic.to} current={owner} />{/if}
                {#each traffic.otherRecipients ?? [] as recipient (recipient)}
                  <span aria-hidden="true">,</span><AgentName name={recipient} current={owner} />
                {/each}
                {#if traffic.detail && (!entry.assignment || traffic.kind !== "message")}<Trace.Description
                    class="text-muted">{traffic.detail}</Trace.Description
                  >{/if}
              </Trace.Line>
            </Message.Header>
            {#if body}
              <!-- A task is long and its agent's own view leads with it; elsewhere
                 it opens with its first lines. -->
              {#if traffic.kind === "start" && traffic.to !== owner}
                <Excerpt text={body} noun="task" />
              {:else if reply && first?.summary}
                <AssistantMarkdown text={first.summary} context={replyContext} />
                <details class="group/disclosure">
                  <summary class="{summary} {caret} min-h-6 text-small text-muted">Details</summary>
                  <AssistantMarkdown text={first.details ?? body} context={replyContext} />
                </details>
              {:else if reply}
                <Excerpt text={first?.details ?? body} />
              {:else}
                <Markdown text={body} />
              {/if}
            {/if}
          </Message.Content>
        </Message.Root>
      {:else if entry.kind === "question_reply" && entry.questionReply}
        {@const anchor = entry.questionReply}
        <button
          type="button"
          class="group/anchor flex min-h-6 w-full min-w-0 items-baseline gap-1.5 text-left text-small text-muted transition-colors hover:text-ink"
          onclick={() =>
            onjump?.({
              turnId: anchor.targetTurnId,
              itemId: anchor.targetItemId,
              seq: anchor.targetSeq,
            })}
          title="Jump to original question"
        >
          <span aria-hidden="true" class="shrink-0 text-accent">↩</span>
          <span class="shrink-0 font-medium text-ink">Answered</span>
          <span class="min-w-0 truncate">{entry.text}</span>
          <span
            aria-hidden="true"
            class="ml-auto shrink-0 text-tiny opacity-60 transition-opacity group-hover/anchor:opacity-100"
            >↗</span
          >
        </button>
      {:else if first?.kind === "compaction"}
        {#if !first.detailsAvailable}
          <span class={compactionRow}><span aria-hidden="true">◉</span>{first.label}</span>
        {:else if ondetails}
          <button type="button" class={compactionLink} onclick={ondetails}>
            <span aria-hidden="true">◉</span>{first.label}
          </button>
        {:else}
          <details>
            <summary class="{compactionLink} cursor-pointer list-none">
              <span aria-hidden="true">◉</span>{first.label}
            </summary>
            <Markdown text={first.body || "Compaction summary unavailable."} />
          </details>
        {/if}
      {:else if prose}
        <Message.Root>
          <Message.Content class="document text-base leading-[1.5625]"
            ><AssistantMarkdown
              text={entry.text ?? ""}
              itemId={entry.itemId}
              ui={entry.ui}
              streaming={entry.running}
              codeHeaders={!activeTurn && !entry.running}
              copyText={responseCopy}
            /></Message.Content
          >
        </Message.Root>
      {:else if entry.kind === "figure"}
        <FigureView raw={entry.text ?? ""} />
      {:else if entry.kind === "reasoning"}
        {#if reasoning.length > 1}
          <Reasoning
            heading={thinking}
            label={latestThought?.label}
            running={latestThought?.live}
            defaultOpen={expandThoughts}
            liveContent={latestThought?.live ? liveThoughtContent : undefined}
          >
            {#each reasoning as value, i (i)}
              {#if !value.live}{@render thoughtRow(value)}{/if}
            {/each}
          </Reasoning>
        {:else if reasoning[0]}
          {@render thoughtRow(reasoning[0])}
        {/if}
      {:else if entry.kind === "hook"}
        <div class="flex min-h-[26px] items-center gap-2 text-small text-muted">
          <span
            class={[
              "flex size-3.5 flex-none items-center justify-center",
              hookFailed && "text-negative",
            ]}><Icon name="hook" size={14} /></span
          >
          <span class="min-w-0 truncate" title={first?.label ?? entry.text} {@attach measureHook}
            >{@html inline(first?.label ?? entry.text ?? "")}</span
          >
          {#if hookFailed}<Tag tone="negative">{first?.hook?.status ?? "failed"}</Tag>{/if}
          {#if first?.duration}<span class="font-mono tabular-nums">{duration(first.duration)}</span
            >{/if}
        </div>
        <!-- A hook shows its model-visible output or failure reason. -->
        {#if first?.tail?.length}
          <pre
            class={[
              "mt-0.5 mb-1.5 ml-[21px] rounded-card px-2.5 py-1.5 text-small leading-[18px] whitespace-pre-wrap wrap-break-word",
              hookFailed ? "bg-negative-tint text-negative-ink" : "bg-raised text-muted",
            ]}>{first.tail.join("\n")}</pre>
        {/if}
      {:else if views}
        {@const paths = views.map(
          (view) => view.values?.[0]?.reads?.[0]?.path ?? view.values?.[0]?.path ?? "",
        )}
        <div class={toolGrid}>
          {#if views.length === 1}
            <ValueRow
              value={entry.values![0]}
              {groupWorkdir}
              {workspace}
              {onchanges}
              {hasSavedChange}
            />
          {:else}
            <div class="col-span-full grid grid-cols-subgrid items-start py-[5px]">
              <Trace.Line
                title={first?.verb}
                class={[
                  "min-h-5 gap-2 text-small font-medium whitespace-nowrap",
                  preferences.eventLabels && "max-sm:col-span-full",
                ]}
              >
                <Trace.Icon class="size-3.5 text-kind-read"><ImageIcon /></Trace.Icon>
                <Trace.Title class={preferences.eventLabels ? "text-muted" : "sr-only"}
                  >{first?.verb}</Trace.Title
                >
              </Trace.Line>
              <span class="text-muted">{views.length} images</span>
            </div>
          {/if}
          <div class="col-[2/-1] flex min-w-0 flex-wrap gap-3 pt-1 pb-2.5 max-sm:col-span-full">
            {#each views as view, i (view.seq)}
              {#each view.images ?? [] as image, index (`${image}:${index}`)}
                <div class="min-w-0">
                  <UserImage
                    entry={view}
                    {image}
                    {index}
                    label="{(view.values?.[0]?.verb ?? '').toLowerCase() === 'generated'
                      ? 'Generated'
                      : 'Viewed'} image {paths[i]}"
                    small={views.length > 1}
                  />
                  {#if views.length > 1}<p
                      class="mt-1 w-44 max-w-full truncate font-mono text-tiny text-muted"
                      title={paths[i]}
                    >
                      <Path path={basename(paths[i])} title={paths[i]} />
                    </p>{/if}
                </div>
              {/each}
            {/each}
          </div>
        </div>
      {:else if progress}
        <!-- Agent operations share the compact progress row, including lists
             and requests without wait targets. -->
        {#each entry.values ?? [] as value, i (i)}
          {@render agentProgress(value)}
        {/each}
      {:else if entry.values?.length}
        {#snippet toolRows()}
          <!-- Tool rows sit on the page without a frame; their output wells
             are the only raised surface. -->
          <Trace.Root class={toolGrid}>
            {#each rows as { value, index, hidden, hiddenCount, inlineFold } (index)}
              {#if edits.via.has(index)}{@render via(index)}{/if}
              {#if value.kind === "message"}
                <Message.Root
                  data-ai-element="subagent"
                  class="col-span-full border-l-2 py-0.5 pl-3.5 {edges.message}"
                >
                  <Message.Content class="gap-0">
                    <Message.Header class="mb-1 px-0 font-normal">
                      <Trace.Line class="flex-wrap items-baseline gap-x-1.5 text-small">
                        <Trace.Icon class="size-3.5 {glyphs.message}">✉</Trace.Icon>
                        <AgentName name={value.from ?? ""} current={owner} />
                        <span class="text-muted">→</span>
                        <AgentName name={value.to ?? ""} current={owner} />
                      </Trace.Line>
                    </Message.Header>
                    {#if value.summary}
                      {@const context = referenceContext(value.body ?? "")}
                      <AssistantMarkdown text={value.summary} {context} />
                      <details class="group/disclosure">
                        <summary class="{summary} {caret} min-h-6 text-small text-muted"
                          >Details</summary
                        >
                        <AssistantMarkdown text={value.details ?? value.body ?? ""} {context} />
                      </details>
                    {:else}
                      <Excerpt
                        text={value.details ?? value.body ?? ""}
                        noun={value.details ? "reply" : "message"}
                      />
                    {/if}
                  </Message.Content>
                </Message.Root>
              {:else if value.kind === "progress" && (value.from || value.waits?.length)}
                {@render agentProgress(value)}
              {:else if value.kind === "progress"}
                <p class="col-span-full py-[5px] text-muted">
                  {progressText(value, (name) => streams.current.label(name))}
                </p>
              {:else if hidden}
                {@const count = hiddenCount ?? value.hiddenEdits ?? hidden.length}
                {@const renderedHidden = entry.content && !inlineFold ? [] : hidden}
                {@const visibleCount = shownFolded[index] ?? expandedEditBatch}
                <details
                  class="group/disclosure col-span-full py-1"
                  ontoggle={(event) => {
                    openFiles[index] = event.currentTarget.open;
                  }}
                >
                  <summary
                    class="{summary} {caret} min-h-8 text-small text-muted pointer-coarse:min-h-11"
                  >
                    {count} more {count === 1 ? "file" : "files"}
                  </summary>
                  {#if openFiles[index]}
                    <div class={toolGrid}>
                      {#each renderedHidden.slice(0, visibleCount) as file, i (i)}{#if i && edits.via.has(index + i)}{@render via(
                            index + i,
                          )}{/if}<ValueRow
                          value={file}
                          {onload}
                          {groupWorkdir}
                          {workspace}
                          {onchanges}
                          {hasSavedChange}
                        />{/each}
                      {#if renderedHidden.length > visibleCount}
                        <button
                          type="button"
                          class="col-span-full justify-self-start py-1 text-small text-muted underline underline-offset-4 hover:text-ink"
                          onclick={() => {
                            shownFolded[index] = visibleCount + expandedEditBatch;
                          }}
                        >
                          Show {Math.min(expandedEditBatch, renderedHidden.length - visibleCount)} more
                          of {renderedHidden.length - visibleCount} remaining
                        </button>
                      {/if}
                    </div>
                  {/if}
                </details>
              {:else if value.kind === "attachments"}
                {#each value.params ?? [] as param, parameter (parameter)}
                  <ValueRow
                    value={{ ...param, verb: parameter === 0 ? "Attach" : "" }}
                    {onload}
                    {groupWorkdir}
                    {workspace}
                    {onchanges}
                    {hasSavedChange}
                    outputLang={outputLanguage(value.params ?? [], parameter)}
                  />
                {/each}
              {:else if !pending(value)}
                <ValueRow
                  value={index === 0 && trailingDuration
                    ? { ...value, duration: undefined }
                    : value}
                  contentRef={entry.content}
                  {onload}
                  {groupWorkdir}
                  {workspace}
                  {onchanges}
                  {hasSavedChange}
                  outputLang={outputLanguage(values, index)}
                />
              {/if}
            {/each}
            {#if trailingDuration}
              <span
                class="col-span-full py-[5px] text-right font-mono text-small text-muted tabular-nums"
              >
                {duration(trailingDuration)}
              </span>
            {/if}
          </Trace.Root>
        {/snippet}
        {@render toolRows()}
        {#if entry.images?.length || entry.audio?.length}
          <div class="flex flex-wrap items-start gap-2 pt-1 pb-2">
            {#each entry.images ?? [] as image, index (`${image}:${index}`)}
              <UserImage {entry} {image} {index} label={`Tool image ${index + 1}`} small />
            {/each}
            {#each entry.audio ?? [] as audio, index (`${audio}:${index}`)}
              <!-- Native tool output may include audio without a supplied transcript. -->
              <!-- svelte-ignore a11y_media_has_caption -->
              <audio
                aria-label={`Tool audio ${index + 1}`}
                src={audio}
                controls
                preload="none"
                {...{ loading: "lazy" }}
                class="max-w-full"
              ></audio>
            {/each}
          </div>
        {/if}
      {:else if entry.text}
        <Markdown text={entry.text} />
      {/if}
      {#if entry.sourceReceipts?.length}
        <Trace.Root class={toolGrid}>
          {#each entry.sourceReceipts as receipt, i (i)}
            <ValueRow value={receipt} {workspace} />
          {/each}
        </Trace.Root>
      {/if}
    </div>
  {/if}
</article>
