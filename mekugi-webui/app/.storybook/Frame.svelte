<script lang="ts">
  import KeyboardFocus from "../src/lib/ui/KeyboardFocus.svelte";
  import { untrack, type Snippet } from "svelte";
  import { appearance, type Theme } from "../src/lib/theme.svelte";
  import { preferences, type Palette } from "../src/lib/preferences.svelte";
  import * as Tooltip from "../src/lib/ui/tooltip";

  let { theme, palette, children }: { theme: Theme; palette: Palette; children: Snippet } =
    $props();

  $effect.pre(() => {
    appearance.choice = theme;
    preferences.palette = palette;
    untrack(() => {
      appearance.apply();
      preferences.apply();
    });
  });
</script>

<KeyboardFocus />
<Tooltip.Provider delayDuration={300}>
  {@render children()}
</Tooltip.Provider>
