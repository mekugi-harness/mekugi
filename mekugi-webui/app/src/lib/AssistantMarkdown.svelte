<script lang="ts">
  import type { Entry } from "./protocol";
  import type { Env } from "markdown-it";
  import { createAssistantBlocksParser } from "./markdown";
  import Markdown from "./Markdown.svelte";
  import FigureView from "./FigureView.svelte";

  let {
    text,
    itemId,
    ui,
    breaks,
    quiet,
    streaming,
    codeHeaders,
    context,
  }: {
    text: string;
    itemId?: string;
    ui?: Entry["ui"];
    breaks?: boolean;
    quiet?: boolean;
    streaming?: boolean;
    codeHeaders?: boolean;
    context?: Env;
  } = $props();
  const parseBlocks = createAssistantBlocksParser();
  const answer = $derived(parseBlocks(text, context));
  // Commit in place. The draft occupies the very same part as the eventual
  // fence, even when there is no preceding prose or there are earlier views.
  const parts = $derived(
    ui ? [...(answer?.parts ?? (text.trim() ? [{ text }] : [])), ui] : answer?.parts,
  );
</script>

{#if parts}
  <div class="grid min-w-0 grid-cols-1 gap-4">
    {#each parts as part, i (i)}
      {#if "view" in part}
        {#key itemId}<FigureView raw={part.view} block={i} />{/key}
      {:else}
        <Markdown
          text={part.text}
          context={answer?.context ?? context}
          {itemId}
          {streaming}
          {codeHeaders}
          {breaks}
          {quiet}
        />
      {/if}
    {/each}
  </div>
{:else}
  <Markdown {text} {quiet} {breaks} {itemId} {streaming} {codeHeaders} {context} />
{/if}
