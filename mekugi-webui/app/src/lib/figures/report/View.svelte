<script lang="ts">
  import FigureView from "../../FigureView.svelte";
  import type { Model } from "./model";
  let { model, preview }: { model: Model; preview: boolean } = $props();
</script>

<div class="grid min-w-0 grid-cols-1 gap-4 text-base leading-relaxed">
  {#each model.blocks as block, i (i)}
    {#if block.kind === "heading"}
      <h3 class="font-semibold text-balance whitespace-pre-wrap">{block.text}</h3>
    {:else if block.kind === "figure"}
      <FigureView embedded={block.figure} {preview} />
    {:else}
      <p class="whitespace-pre-wrap">{block.text}</p>
    {/if}
  {/each}
</div>
