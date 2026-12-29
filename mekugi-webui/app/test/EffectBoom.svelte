<script lang="ts">
  let { boom = false }: { boom?: boolean } = $props();

  $effect(() => {
    if (boom) throw new Error("Simulated transcript effect crash");
  });
</script>

<p data-testid="transcript-ok">Transcript healthy</p>
