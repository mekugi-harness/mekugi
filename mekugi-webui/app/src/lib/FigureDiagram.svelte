<script lang="ts">
  import type { DiagramFigure } from "./figure";
  import View from "./figures/diagram/View.svelte";
  let {
    figure,
    selectedNode,
    preview,
  }: { figure: DiagramFigure; selectedNode?: string; preview: boolean } = $props();
</script>

{#if figure.nodes.length > 24 || figure.edges.length > 48}
  <p>Invalid diagram data</p>
{:else}
  <View model={{ ...figure, family: "diagram" }} {selectedNode} {preview} />
{/if}
