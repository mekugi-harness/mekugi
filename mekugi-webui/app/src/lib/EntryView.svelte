<script lang="ts">
  import ImageIcon from "@lucide/svelte/icons/image";
  import Path from "./Path.svelte";
  import AgentName from "./AgentName.svelte";
  import UserImage from "./UserImage.svelte";
  import Excerpt from "./Excerpt.svelte";
  import { basename, duration, progressText } from "./format";
  import { outputLanguage } from "./highlight";
  import { failed, isUser, reasoningBody } from "./kinds";
  import Markdown from "./Markdown.svelte";
  import { inline, referenceContext } from "./markdown";
  import { observeOverflow } from "./overflow";
  import type { TimestampMode } from "./preferences.svelte";
  import type { Entry, Value } from "./protocol";
  import { streams } from "./stream.svelte";
  import Icon from "./ui/Icon.svelte";
  import Reasoning from "./ui/ai/Reasoning.svelte";
  import * as Bubble from "./ui/bubble";
  import * as Message from "./ui/message";
  import * as Trace from "./ui/trace";
  import { caret } from "./ui/styles";
  import Tag from "./ui/Tag.svelte";
  import ValueRow from "./ValueRow.svelte";
  import Wait from "./Wait.svelte";

  // at is the time stamp stamp names, empty when it repeats the previous
  // row's. owner is the agent whose activity the transcript shows. views are
  // the images an agent viewed in a row, starting with entry; thoughts are its
  // consecutive reasoning entries, likewise.
  let {
    entry,
    at,
    stamp,
    timestampMode = "auto",
    expandThoughts = false,
    turn,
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
  }: {
    entry: Entry;
    at: string;
    stamp: string;
    timestampMode?: TimestampMode;
    expandThoughts?: boolean;
    turn?: number;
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
  } = $props();

  const user = $derived(isUser(entry));
  // A compound command's result row has nothing to show until it settles.
  const pending = (value: Value) =>
    value.batchExit &&
    !value.code &&
    !value.codeLines &&
    !value.tailLines &&
    !value.tail?.length &&
    value.exitCode == null &&
    !value.duration &&
    !value.running;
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
  // Keep an inspected live command mounted as it settles, so completing
  // the command never takes keyboard focus off a file link.
  let inspectingLive = $state(false);
  // Only fold source steps of one successful read/search invocation. The
  // command result tells us nothing about which individual steps ran.
  const inspection = $derived.by(() => {
    const result = values.at(-1);
    if (
      entry.kind !== "tool" ||
      inspectingLive ||
      entry.running ||
      entry.outcome ||
      entry.sourceReceipts?.length ||
      values.length < 3 ||
      !result?.batchExit ||
      result.kind !== "op" ||
      result.verb !== "Ran" ||
      result.exitCode !== 0
    )
      return;
    let reads = 0,
      searches = 0;
    for (const value of values) {
      if (
        value.workdir !== result.workdir ||
        value.approval ||
        value.running ||
        value.live ||
        value.pending ||
        value.skipped ||
        value.effect ||
        value.changes ||
        failed(value)
      )
        return;
      if (value === result) break;
      if (value.kind !== "op" && value.kind !== "reads") return;
      if (value.verb === "Read") reads++;
      else if (value.verb === "Search") searches++;
      else return;
    }
    return [
      reads && (reads === 1 ? "1 read step" : reads + " read steps"),
      searches && (searches === 1 ? "1 search step" : searches + " search steps"),
      result.duration && duration(result.duration),
    ]
      .filter(Boolean)
      .join(" · ");
  });
  let openFiles = $state<Record<number, boolean>>({});
  const rows = $derived.by(() => {
    const out: { value: Value; index: number; hidden?: Value[] }[] = [];
    for (let i = 0; i < values.length;) {
      const value = values[i];
      const count = value.hiddenEdits ?? 0;
      out.push({ value, index: i, hidden: count ? values.slice(i, i + count) : undefined });
      i += entry.content ? 1 : Math.max(1, count);
    }
    return out;
  });
  $effect(() => {
    if (entry.content && rows.some(({ value, index }) => value.hiddenEdits && openFiles[index]))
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
      label={value.label}
      running={value.live}
      defaultOpen={expandThoughts}
    >
      <Markdown text={content} quiet />
    </Reasoning>
  {:else}
    <Reasoning
      heading={value.live ? undefined : thought(value.thought)}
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
    class="col-span-full flex min-h-[26px] items-start gap-2 py-[3px] text-small text-muted"
  >
    <span class={["flex h-4 flex-none items-center", value.live && "animate-blink"]}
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
      "col-span-full grid grid-cols-subgrid items-baseline py-[5px]",
      group.effect && "ml-3 border-l border-rule pl-3",
    ]}
  >
    <span class="text-small font-medium text-muted max-sm:col-span-full">Via</span>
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
    user
      ? "mt-5 max-w-[85%] pb-3 max-sm:max-w-[90%]"
      : ["group/entry relative", prose ? "pt-3 pb-1.5" : "py-0.5"],
  ]}
  data-kind={entry.kind}
>
  {#if user}
    <Message.Root align="end">
      <Message.Content class="w-auto max-w-full">
        <Bubble.Root align="end" variant="muted" class="max-w-full">
          <Bubble.Content class="rounded-2xl border-0 px-4 py-3 text-[15px] leading-6 text-ink">
            <Message.Header class="mb-1 items-baseline gap-2 px-0 text-tiny font-normal text-muted">
              <span class="sr-only">You</span>{#if turn}<span class="tabular-nums">Turn {turn}</span
                >{/if}
              {#if at && timestampMode !== "off"}<time
                  class={[
                    "ml-auto pl-3 tabular-nums",
                    timestampMode === "hover" &&
                      "opacity-0 transition-opacity group-hover/row:opacity-100 group-focus-within/row:opacity-100 touch:opacity-100",
                  ]}
                  title={stamp}>{at}</time
                >{/if}
            </Message.Header>
            {#if entry.images?.length}<div class="mb-3 flex flex-wrap gap-2">
                {#each entry.images as image, index (`${image}:${index}`)}<UserImage
                    {entry}
                    {image}
                    {index}
                  />{/each}
              </div>{/if}
            <Markdown text={entry.text ?? ""} spans={entry.spans} userMessage />
          </Bubble.Content>
        </Bubble.Root>
      </Message.Content>
    </Message.Root>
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
                <Markdown text={first.summary} context={replyContext} />
                <details class="group/disclosure">
                  <summary class="{summary} {caret} min-h-6 text-small text-muted">Details</summary>
                  <Markdown text={first.details ?? body} context={replyContext} />
                </details>
              {:else if reply}
                <Excerpt text={first?.details ?? body} />
              {:else}
                <Markdown text={body} />
              {/if}
            {/if}
          </Message.Content>
        </Message.Root>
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
          <Message.Content class="text-[15px] leading-6"
            ><Markdown text={entry.text ?? ""} /></Message.Content
          >
        </Message.Root>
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
        <div
          class="grid grid-cols-[max-content_minmax(0,1fr)_auto] gap-x-3 max-sm:grid-cols-[minmax(0,1fr)_auto]"
        >
          {#if views.length === 1}
            <ValueRow
              value={entry.values![0]}
              {groupWorkdir}
              {workspace}
              {onchanges}
              {hasSavedChange}
            />
          {:else}
            <div class="col-span-full grid grid-cols-subgrid items-baseline py-[5px]">
              <Trace.Line
                class="gap-2 text-small font-medium whitespace-nowrap max-sm:col-span-full"
              >
                <Trace.Icon class="size-3.5 text-kind-read"><ImageIcon /></Trace.Icon>
                <Trace.Title class="text-muted">{first?.verb}</Trace.Title>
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
          <Trace.Root
            onfocusin={() => {
              if (entry.running) inspectingLive = true;
            }}
            class="grid grid-cols-[max-content_minmax(0,1fr)_auto] gap-x-3 gap-y-0 max-sm:grid-cols-[minmax(0,1fr)_auto]"
          >
            {#each rows as { value, index, hidden } (index)}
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
                      <Markdown text={value.summary} {context} />
                      <details class="group/disclosure">
                        <summary class="{summary} {caret} min-h-6 text-small text-muted"
                          >Details</summary
                        >
                        <Markdown text={value.details ?? value.body ?? ""} {context} />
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
                <details
                  class="group/disclosure col-span-full py-1"
                  ontoggle={(event) => {
                    openFiles[index] = event.currentTarget.open;
                  }}
                >
                  <summary
                    class="{summary} {caret} min-h-8 text-small text-muted pointer-coarse:min-h-11"
                  >
                    {value.hiddenEdits} more {value.hiddenEdits === 1 ? "file" : "files"}
                  </summary>
                  <div
                    class="grid grid-cols-[max-content_minmax(0,1fr)_auto] gap-x-3 max-sm:grid-cols-[minmax(0,1fr)_auto]"
                  >
                    {#each entry.content ? [] : hidden as file, i (i)}{#if i && edits.via.has(index + i)}{@render via(
                          index + i,
                        )}{/if}<ValueRow
                        value={file}
                        {onload}
                        {groupWorkdir}
                        {workspace}
                        {onchanges}
                        {hasSavedChange}
                      />{/each}
                  </div>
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
                  {value}
                  {onload}
                  {groupWorkdir}
                  {workspace}
                  {onchanges}
                  {hasSavedChange}
                  outputLang={outputLanguage(values, index)}
                />
              {/if}
            {/each}
          </Trace.Root>
        {/snippet}
        {#if inspection}
          <details class="group/disclosure">
            <summary
              class="{caret} flex min-h-8 items-center gap-2 text-small text-muted hover:text-ink pointer-coarse:min-h-11 max-sm:min-h-11"
            >
              {inspection}
            </summary>
            {@render toolRows()}
          </details>
        {:else}
          {@render toolRows()}
        {/if}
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
        <Trace.Root
          class="grid grid-cols-[max-content_minmax(0,1fr)_auto] gap-x-3 max-sm:grid-cols-[minmax(0,1fr)_auto]"
        >
          {#each entry.sourceReceipts as receipt, i (i)}
            <ValueRow value={receipt} {workspace} />
          {/each}
        </Trace.Root>
      {/if}
    </div>
  {/if}
</article>
