<script lang="ts">
  import { keycaps } from "../shortcuts.svelte";
  import { kbd } from "./styles";

  let { binding }: { binding: string } = $props();
</script>

<span class="inline-flex shrink-0 items-center gap-1 tracking-normal">
  {#each keycaps(binding) as key}
    <kbd class={kbd}>{key}</kbd>
  {/each}
</span>
