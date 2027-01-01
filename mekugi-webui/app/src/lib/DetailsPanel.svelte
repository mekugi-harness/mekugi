<script lang="ts">
  import { getAbortSignal, tick } from "svelte";
  import { textUploadFrames } from "./attachments";
  import ApprovalBadge from "./ApprovalBadge.svelte";
  import Alert from "./ui/Alert.svelte";
  import { commandResult } from "./command";
  import { normalizeWorkdir } from "./workdir";
  import Code from "./Code.svelte";
  import { detailRange, type DetailLink, type LineRange } from "./detail-link";
  import { workspacePath } from "./diff";
  import WrapText from "@lucide/svelte/icons/wrap-text";
  import DiffView from "./DiffView.svelte";
  import { preferences } from "./preferences.svelte";
  import { pathLanguage } from "./highlight";
  import { contextResetLabel, duration } from "./format";
  import type { Machine } from "./hub.svelte";
  import AssistantMarkdown from "./AssistantMarkdown.svelte";
  import Markdown from "./Markdown.svelte";
  import { itemApproval, type Entry, type ReviewFile, type ThreadItem } from "./protocol";
  import ReferenceSelection, { type SelectionActions } from "./ReferenceSelection.svelte";
  import ResponseCopy from "./ResponseCopy.svelte";
  import type { AcpStreamAdapter } from "./acp-stream.svelte";
  import SourceDetails from "./SourceDetails.svelte";
  import { mcpToolEnvelope, streams } from "./stream.svelte";
  import { errorText } from "./transport";
  import Button from "./ui/Button.svelte";
  import { Skeleton } from "./ui/skeleton";

  let {
    entry,
    link,
    machine,
    acpStream,
    thread,
    onclose,
    selectionActions,
    onchanges,
    hasSavedChange,
  }: {
    entry?: Entry;
    link?: DetailLink;
    machine: Machine;
    acpStream?: AcpStreamAdapter;
    thread: string;
    onclose: () => void;
    selectionActions?: SelectionActions;
    onchanges?: (paths: string[]) => void;
    hasSavedChange?: (paths: string[]) => boolean;
  } = $props();

  let snapshot = $state.raw<ThreadItem | undefined>();
  let file = $state<string>();
  let loadedFileKey = $state<string>();
  let edit = $state.raw<{ workspace: string; files: ReviewFile[] }>();
  let loading = $state(false);
  let error = $state<string | undefined>();
  let content = $state<HTMLDivElement>();
  let mark = $state<HTMLElement>();

  const activityItem = $derived.by(() => {
    const ref = entry?.content;
    if (link || !ref?.turnId || !ref.itemId) return;
    const stream = streams.current;
    if (stream.threadId === thread && stream.machine === machine) {
      return stream.activityDetailsItem(ref.turnId, ref.itemId);
    }
  });
  const hasActivityItem = $derived(activityItem !== undefined);
  const attachmentDetails = $derived(
    !link && (entry?.kind === "attachments" || !!entry?.sourceReceipts?.length),
  );
  const retainedEdit = $derived(!link && entry?.retainedFileChange);
  // A receipt can only refer to the entry in this stream. A stale selection
  // must not fall through to a content read against a different thread.
  const item = $derived(activityItem ?? (attachmentDetails ? undefined : snapshot));
  const approval = $derived.by(() => {
    if (!item || (item.type !== "commandExecution" && item.type !== "fileChange")) return;
    const stream = streams.current;
    return stream.threadId === thread && stream.machine === machine
      ? stream.approvalForItem(entry?.content?.turnId, item)
      : itemApproval(item);
  });

  $effect(() => {
    const target = link;
    const owner = machine;
    const id = thread;
    const ref = entry?.content;
    const fileKey =
      target?.kind === "file"
        ? JSON.stringify([owner.id, acpStream?.agentId, id, acpStream?.workspace, target.path])
        : undefined;
    const keepFile = fileKey !== undefined && fileKey === loadedFileKey && file !== undefined;
    snapshot = undefined;
    edit = undefined;
    if (!keepFile) {
      file = undefined;
      loadedFileKey = undefined;
    }
    error = undefined;
    loading = false;
    if (attachmentDetails || (!retainedEdit && hasActivityItem) || (!target && !ref?.itemId))
      return;
    if (!keepFile) loading = true;
    const signal = getAbortSignal();
    const request =
      target?.kind === "file"
        ? acpStream
          ? acpStream.file(target.path, signal)
          : owner.resource<{ text: string }>(
              "file",
              { thread: id, body: { path: target.path } },
              { signal },
            )
        : target?.kind === "capture"
          ? streams.current.readEditDetails(target.itemId, signal, target.path)
          : retainedEdit && (entry?.editItemIds?.length || ref?.itemId)
            ? streams.current.readEditDetails(entry?.editItemIds ?? ref!.itemId!, signal)
            : streams.current.readContent(
                target?.kind === "run" ? { itemId: target.itemId } : ref!,
                signal,
              );
    void request
      .then((res) => {
        if (signal.aborted) return;
        if ("text" in res) {
          file = res.text;
          loadedFileKey = fileKey;
        } else if ("files" in res) edit = res;
        else if (target?.kind !== "run" || res.item?.type === "commandExecution")
          snapshot = res.item;
        else error = "The referenced command output is unavailable.";
      })
      .catch((failure) => {
        if (!signal.aborted) error = errorText(failure);
      })
      .finally(() => {
        if (!signal.aborted) loading = false;
      });
  });

  $effect(() => {
    const target = mark;
    void link?.range?.first;
    void link?.range?.last;
    void file;
    const pane = content;
    // Scroll only the pane: scrollIntoView would also scroll the page and app shell.
    if (target && pane)
      void tick().then(() => {
        if (!target.isConnected) return;
        const view = pane.getBoundingClientRect();
        const range = target.getBoundingClientRect();
        pane.scrollTop += range.top - view.top - (view.height - range.height) / 2;
      });
  });
</script>

{#snippet source(code: string, lang?: string, range?: LineRange, command = false)}
  {@const surface =
    "min-h-7 overflow-auto pr-9 text-code max-sm:min-h-11 max-sm:pr-12 pointer-coarse:min-h-11 pointer-coarse:pr-12"}
  {@const excerpt = range && detailRange(code, range, command)}
  {#if range && !excerpt}
    <Alert class="mb-2">The referenced {command ? "output" : "file"} lines are unavailable.</Alert>
  {/if}
  {#if excerpt || code}
    <div class="relative">
      {#if code}
        <div class="pointer-events-none sticky top-0 z-10 flex h-0 justify-end">
          <div class="pointer-events-auto flex items-center gap-1 rounded-control bg-surface/90">
            <ResponseCopy
              text={code}
              variant="code"
              label={command ? "Copy output" : undefined}
              copied={command ? "Output copied." : undefined}
            />
          </div>
        </div>
      {/if}
      {#if excerpt}
        <pre class={surface}><code class="block w-max min-w-full"
            >{#if excerpt.before}<span class="block min-h-lh px-2"
              ><Code code={excerpt.before.replace(/\r?\n$/, "")} {lang} /></span
            >{/if}<mark
              bind:this={mark}
              class="code-range block min-h-lh bg-active px-2 text-ink shadow-[inset_2px_0_var(--accent)]"
              aria-label={`Lines ${range?.first}–${range?.last}`}
              ><Code code={excerpt.marked} {lang} /></mark
            >{#if excerpt.after}<span class="block min-h-lh px-2"
              ><Code code={excerpt.after.replace(/^\r?\n/, "")} {lang} /></span
            >{/if}</code
          ></pre>
      {:else}
        <pre class={surface}><Code {code} {lang} /></pre>
      {/if}
    </div>
  {/if}
{/snippet}

<div id="activity-details" class="flex h-full min-h-0 flex-col">
  <div class="flex min-h-9 items-center justify-between gap-2 bg-raised/50 pr-1.5 pl-4">
    <h2
      class="truncate text-small font-medium text-muted"
      title={link?.kind === "file" ? link.label : undefined}
    >
      {link?.kind === "file"
        ? link.label
        : link?.kind === "capture"
          ? "Captured change"
          : link?.kind === "run"
            ? "Command output"
            : entry?.kind === "user"
              ? "Your message"
              : (entry?.kind ?? "Details")}
    </h2>
    <div class="flex flex-none items-center gap-1">
      {#if link?.kind === "file" && hasSavedChange?.([link.path]) && onchanges}
        <Button
          variant="quiet"
          size="sm"
          icon="diff"
          label={`Saved Diff for ${link.label}`}
          onclick={() => onchanges([link.path])}
        >
          Saved Diff
        </Button>
      {/if}
      {#if edit}
        <Button
          variant="quiet"
          shape="icon"
          size="sm"
          tooltip
          aria-pressed={preferences.diffWrap}
          label={preferences.diffWrap ? "Disable line wrapping" : "Enable line wrapping"}
          onclick={() => preferences.toggleDiffWrap()}
        >
          <WrapText aria-hidden="true" />
        </Button>
      {/if}
      <Button variant="quiet" size="sm" icon="close" label="Close details" onclick={onclose} />
    </div>
  </div>
  {#if selectionActions}
    <ReferenceSelection
      root={content}
      description="dialog"
      source={link?.kind === "file" ? link.path : ""}
      actions={selectionActions}
    />
  {/if}
  <div bind:this={content} class="min-h-0 flex-1 overflow-y-auto px-3 py-3 text-small">
    {#if attachmentDetails && !item}
      <p class="text-muted">Attachment content unavailable.</p>
    {:else if (!hasActivityItem || retainedEdit) && error}
      <Alert>{error}</Alert>
    {:else if (!hasActivityItem || retainedEdit) && loading}
      <div class="grid gap-2" role="status" aria-busy="true" aria-label="Loading item details">
        <Skeleton class="h-4 w-3/4 bg-active" />
        <Skeleton class="h-24 w-full bg-active" />
      </div>
    {:else if file !== undefined && link?.kind === "file"}
      {@render source(file, pathLanguage(link.path), link.range)}
    {:else if edit}
      {#if approval}
        <div class="mb-2"><ApprovalBadge {approval} /></div>
      {/if}
      {#each edit.files as file}
        <div class="mb-3">
          <div class="mb-1 flex items-center justify-between gap-2">
            <p class="min-w-0 font-mono text-small font-medium wrap-anywhere">
              {workspacePath(file.Path ?? "", edit.workspace)}
            </p>
            {#if file.Diff}
              <ResponseCopy text={file.Diff} variant="code" />
            {/if}
          </div>
          <DiffView {file} workspace={edit.workspace} />
        </div>
      {:else}
        <p class="text-muted">No retained changes for this edit.</p>
      {/each}
    {:else if item}
      {#if approval}
        <div class="mb-2"><ApprovalBadge {approval} /></div>
      {/if}
      {#if item.type === "commandExecution"}
        {@const result = commandResult(item)}
        {@const cwd = normalizeWorkdir(result.workdir, streams.current.session?.workspace)}
        {@render source(item.display?.script ?? item.command, "bash")}
        <p class="my-2 text-muted">
          {#if result.batchExit}
            Batch ·
          {/if}
          {#if approval !== "pending"}
            {result.running ? "Running" : result.failed ? "Failed" : "Completed"}
          {/if}
          {#if result.exitCode != null}
            · exit {result.exitCode}
          {/if}
          {#if result.duration != null}
            · {duration(result.duration)}
          {/if}
          {#if cwd}
            · {cwd}
          {/if}
        </p>
        {@render source(item.aggregatedOutput ?? "", undefined, link?.range, true)}
      {:else if item.type === "fileChange"}
        {#each item.changes as change (change.path)}
          <div class="mb-3">
            <p class="mb-1 font-mono text-small font-medium">{change.path}</p>
            {#if change.diff}
              {@render source(change.diff, "diff")}
            {/if}
          </div>
        {/each}
      {:else if item.type === "functionCallOutput" && item.namespace === "context" && (item.name === "attachments" || item.name === "preload")}
        <SourceDetails sources={item.sourceReceipts ?? []} output={item.output} />
      {:else if item.type === "agentMail" && item.sourceReceipts?.length}
        <Markdown text={item.text} codeHeaders />
        <h4 class="mt-3 mb-1 font-medium">Attachments</h4>
        <SourceDetails sources={item.sourceReceipts} />
      {:else if item.type === "agentMessage"}
        <AssistantMarkdown text={item.text} ui={item.ui} itemId={item.id} codeHeaders />
      {:else if item.type === "mcpToolCall"}
        <p class="mb-2 font-mono text-ink">{item.server}:{item.tool}</p>
        {@render source(mcpToolEnvelope(item), "json")}
      {:else if item.type === "contextResetOutcome"}
        <h3 class="mb-2 font-medium text-ink">Context reset {item.status}</h3>
        {#if item.diagnostic}
          <p class="wrap-anywhere whitespace-pre-wrap">{item.diagnostic}</p>
        {/if}
      {:else if item.type === "contextCompaction"}
        {@const reset = item.summaryFree || item.sourceAcquisition?.purpose === "reload"}
        <h3 class="mb-2 font-medium text-ink">
          {reset ? contextResetLabel(item.contextTokens, item.contextWindow) : "Context compacted"}
        </h3>
        {#if item.startedAtMs != null && item.completedAtMs != null}
          <p class="mb-2 text-muted">Took {duration(item.completedAtMs - item.startedAtMs)}</p>
        {/if}
        {#if item.summary}
          <Markdown text={item.summary} codeHeaders />
        {:else}
          <p class="text-muted">
            {reset ? "No summary was generated." : "No plaintext summary was retained."}
          </p>
        {/if}
        {#if item.sourceAcquisition?.sources.length}
          <h4 class="mt-3 mb-1 font-medium">Reloaded sources</h4>
          <SourceDetails sources={item.sourceAcquisition.sources} />
        {/if}
      {:else if item.type === "userMessage"}
        {#if entry?.spilled?.meta}
          <p class="mb-2 text-muted tabular-nums">{entry.spilled.meta}</p>
        {/if}
        {#each item.content as part}
          {#if part.type === "text"}
            {@const frames = textUploadFrames(part.text)}
            {#if frames.length}
              {#each frames as frame}
                {@render source(frame)}
              {/each}
            {:else}
              <Markdown text={part.text} codeHeaders />
            {/if}
          {/if}
        {/each}
      {:else if item.type === "reasoning"}
        {#if item.summary.some((section) => section.trim())}
          <Markdown
            text={item.summary.filter((section) => section.trim()).join("\n\n")}
            codeHeaders
          />
        {:else}
          <p class="text-muted">No public summary was provided.</p>
        {/if}
      {:else}
        {@render source(JSON.stringify(item, null, 2), "json")}
      {/if}
    {:else if entry?.text}
      <Markdown text={entry.text} codeHeaders />
    {:else}
      <p class="text-muted">No additional details for this item.</p>
    {/if}
  </div>
</div>
