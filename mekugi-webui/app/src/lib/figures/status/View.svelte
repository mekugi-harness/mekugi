<script lang="ts">
  import type { Model } from "./model";
  let { model }: { model: Model } = $props();
</script>

<p class="text-muted">Unsupported figure type "{model.family}"</p>
