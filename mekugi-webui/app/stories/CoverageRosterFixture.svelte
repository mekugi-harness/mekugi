<script lang="ts">
  import type { ComponentProps } from "svelte";
  import Roster from "../src/lib/Roster.svelte";

  let props: ComponentProps<typeof Roster> = $props();
</script>

<div class="h-full overflow-y-auto px-3 pb-4">
  <Roster {...props} />
</div>
