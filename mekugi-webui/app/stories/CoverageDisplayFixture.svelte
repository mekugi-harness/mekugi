<script lang="ts">
  import DisplayPopover from "../src/lib/DisplayPopover.svelte";
  import { provideSettings } from "../src/lib/Settings.svelte";

  let { hiddenHooks = 7, predictionsAvailable = true } = $props();
  provideSettings(() => {});
</script>

<div class="flex min-h-96 justify-end p-4">
  <DisplayPopover open {hiddenHooks} {predictionsAvailable} />
</div>
