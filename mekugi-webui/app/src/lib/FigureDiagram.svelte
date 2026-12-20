<script lang="ts">
  import type { DiagramFigure } from "./figure";
  import View from "./figures/diagram/View.svelte";
  let { figure, selectedNode }: { figure: DiagramFigure; selectedNode?: string } = $props();
</script>

{#if figure.nodes.length > 24 || figure.edges.length > 48}
  <p>Invalid diagram data</p>
{:else}
  <View model={{ ...figure, family: "diagram" }} {selectedNode} />
{/if}
