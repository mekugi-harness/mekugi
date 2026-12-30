<script lang="ts">
  import { getContext } from "svelte";
  import { runPreviews, type RunSource } from "./inline-details";
  import type { Entry } from "./protocol";
  import type { Env } from "markdown-it";
  import { createAssistantBlocksParser } from "./markdown";
  import Markdown from "./Markdown.svelte";
  import FigureView from "./FigureView.svelte";
  import ResponseCopy from "./ResponseCopy.svelte";

  let {
    text,
    itemId,
    ui,
    breaks,
    quiet,
    streaming,
    codeHeaders,
    copyText,
    context,
  }: {
    text: string;
    itemId?: string;
    ui?: Entry["ui"];
    breaks?: boolean;
    quiet?: boolean;
    streaming?: boolean;
    codeHeaders?: boolean;
    copyText?: string;
    context?: Env;
  } = $props();
  const source = getContext<(() => RunSource | undefined) | undefined>(runPreviews);
  const parseBlocks = createAssistantBlocksParser();
  const answer = $derived(parseBlocks(text, context));
  // Commit in place. The draft occupies the very same part as the eventual
  // fence, even when there is no preceding prose or there are earlier views.
  const parts = $derived(
    ui ? [...(answer?.parts ?? (text.trim() ? [{ text }] : [])), ui] : answer?.parts,
  );
</script>

{#if parts}
  {@const lastPart = parts.at(-1)}
  {@const endsWithView = !!lastPart && "view" in lastPart}
  <div class="grid min-w-0 grid-cols-1 gap-4">
    {#each parts as part, i (i)}
      {#if "view" in part}
        {#key itemId}<FigureView raw={part.view} block={i} />{/key}
      {:else}
        <Markdown
          text={part.text}
          runSource={source?.()}
          context={answer?.context ?? context}
          {itemId}
          {streaming}
          {codeHeaders}
          copyText={i === parts.length - 1 ? copyText : undefined}
          {breaks}
          {quiet}
        />
      {/if}
    {/each}
  </div>
  {#if copyText && endsWithView}
    <div class="mt-1 -ml-2 flex items-center gap-1">
      <ResponseCopy text={copyText} variant="inline" />
    </div>
  {/if}
{:else}
  <Markdown
    runSource={source?.()}
    {text}
    {quiet}
    {breaks}
    {itemId}
    {streaming}
    {codeHeaders}
    {copyText}
    {context}
  />
{/if}
