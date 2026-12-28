<script lang="ts">
  import ApprovalBadge from "./ApprovalBadge.svelte";
  import { commandResult } from "./command";
  import Code from "./Code.svelte";
  import { contextResetLabel, duration } from "./format";
  import AssistantMarkdown from "./AssistantMarkdown.svelte";
  import Markdown from "./Markdown.svelte";
  import { itemApproval, type Entry, type ThreadItem } from "./protocol";
  import ResponseCopy from "./ResponseCopy.svelte";
  import SourceDetails from "./SourceDetails.svelte";
  import { mcpToolEnvelope, streams } from "./stream.svelte";
  import Alert from "./ui/Alert.svelte";
  import { Skeleton } from "./ui/skeleton";
  import { codeBlock } from "./ui/styles";
  import { normalizeWorkdir } from "./workdir";

  let {
    entry,
    item,
    loading = false,
    error,
    onopenpane,
  }: {
    entry: Entry;
    item?: ThreadItem;
    loading?: boolean;
    error?: string;
    onopenpane?: () => void;
  } = $props();

  const attachmentDetails = $derived(
    entry.kind === "attachments" || !!entry.sourceReceipts?.length,
  );
  const approval = $derived.by(() => {
    if (!item || (item.type !== "commandExecution" && item.type !== "fileChange")) return;
    return streams.current.approvalForItem(entry.content?.turnId, item) ?? itemApproval(item);
  });
</script>

{#snippet codeWell(code: string, lang?: string)}
  {#if code}
    <div class="relative mt-1">
      <pre class="{codeBlock} px-3 py-2 pr-9 whitespace-pre-wrap wrap-anywhere"><Code
          {code}
          {lang}
        /></pre>
      <div class="absolute top-1.5 right-1.5 flex items-center gap-1 rounded-control bg-surface/90">
        <ResponseCopy text={code} variant="code" label="Copy" copied="Copied." />
      </div>
    </div>
  {/if}
{/snippet}

<div
  data-inline-details
  class="col-start-2 col-end-4 mt-1 mb-2 ml-[6px] min-w-0 border-l border-rule pl-3.5 text-small leading-5 text-ink"
>
  {#if loading}
    <div class="space-y-1.5 py-1" role="status" aria-label="Loading details">
      <Skeleton class="h-3.5 w-2/3" />
      <Skeleton class="h-3.5 w-1/2" />
    </div>
  {:else if error}
    <Alert>{error}</Alert>
  {:else if attachmentDetails && !item}
    <p class="text-muted">Attachment content unavailable.</p>
  {:else if item}
    {#if approval}
      <div class="mb-1.5"><ApprovalBadge {approval} /></div>
    {/if}
    {#if item.type === "commandExecution"}
      {@const result = commandResult(item)}
      {@const cwd = normalizeWorkdir(result.workdir, streams.current.session?.workspace)}
      {@render codeWell(item.display?.script ?? item.command, "bash")}
      <p class="my-1.5 text-tiny text-muted">
        {#if result.batchExit}Batch ·
        {/if}
        {#if approval !== "pending"}
          {result.running ? "Running" : result.failed ? "Failed" : "Completed"}
        {/if}
        {#if result.exitCode != null}
          · exit {result.exitCode}{/if}
        {#if result.duration != null}
          · {duration(result.duration)}{/if}
        {#if cwd}
          · {cwd}{/if}
      </p>
      {@render codeWell(item.aggregatedOutput ?? "")}
    {:else if item.type === "functionCallOutput" && item.namespace === "context" && (item.name === "attachments" || item.name === "preload")}
      <SourceDetails sources={item.sourceReceipts ?? []} output={item.output} />
    {:else if item.type === "agentMail" && item.sourceReceipts?.length}
      <Markdown text={item.text} quiet />
      <h4 class="mt-2 mb-1 font-medium">Attachments</h4>
      <SourceDetails sources={item.sourceReceipts} />
    {:else if item.type === "agentMessage"}
      <AssistantMarkdown text={item.text} ui={item.ui} itemId={item.id} quiet />
    {:else if item.type === "mcpToolCall"}
      <p class="mb-1 font-mono text-tiny text-muted">{item.server}:{item.tool}</p>
      {@render codeWell(mcpToolEnvelope(item), "json")}
    {:else if item.type === "contextResetOutcome"}
      {#if item.diagnostic}
        <p class="wrap-anywhere whitespace-pre-wrap text-muted">{item.diagnostic}</p>
      {/if}
    {:else if item.type === "contextCompaction"}
      {@const reset = item.summaryFree || item.sourceAcquisition?.purpose === "reload"}
      <p class="mb-1 text-tiny text-muted">
        {reset ? contextResetLabel(item.contextTokens, item.contextWindow) : "Context compacted"}
        {#if item.startedAtMs != null && item.completedAtMs != null}
          · {duration(item.completedAtMs - item.startedAtMs)}
        {/if}
      </p>
      {#if item.summary}
        <Markdown text={item.summary} quiet />
      {:else}
        <p class="text-muted">
          {reset ? "No summary was generated." : "No plaintext summary was retained."}
        </p>
      {/if}
      {#if item.sourceAcquisition?.sources.length}
        <h4 class="mt-2 mb-1 font-medium">Reloaded sources</h4>
        <SourceDetails sources={item.sourceAcquisition.sources} />
      {/if}
    {:else}
      {@render codeWell(JSON.stringify(item, null, 2), "json")}
    {/if}
  {:else if entry.values?.[0]?.body}
    <Markdown text={entry.values[0].body} quiet />
  {:else if entry.text}
    <Markdown text={entry.text} quiet />
  {:else}
    <p class="text-muted">No additional details for this item.</p>
  {/if}
  {#if onopenpane && !loading}
    <div class="mt-1.5 flex justify-end">
      <button
        type="button"
        class="cursor-pointer text-tiny text-muted transition-colors hover:text-ink"
        onclick={onopenpane}
      >
        Open in Details ↗
      </button>
    </div>
  {/if}
</div>
