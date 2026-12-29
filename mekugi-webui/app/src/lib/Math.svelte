<script lang="ts">
  import { formula, mathClass } from "./math";

  let {
    tex,
    display = false,
    streaming = false,
  }: {
    tex: string;
    display?: boolean;
    streaming?: boolean;
  } = $props();
</script>

<span class={mathClass(display)} {@attach formula(tex, display, streaming)}></span>
