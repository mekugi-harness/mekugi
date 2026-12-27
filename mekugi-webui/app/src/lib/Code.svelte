<script lang="ts">
  import {
    breakable,
    cachedHighlight,
    highlight,
    needsAsyncHighlight,
    observeVisible,
  } from "./highlight";

  // Code text, highlighted once near the viewport and its grammar has loaded.
  // Until then, or when lang names no known grammar, it is plain text. wrap
  // lets paths break after a separator for code shown inline.
  let { code, lang, wrap = false }: { code: string; lang?: string; wrap?: boolean } = $props();

  let host = $state<HTMLSpanElement>();
  let result = $state<{ code: string; lang?: string; html?: string }>();
  const initial = $derived(cachedHighlight(code, lang, wrap));
  $effect(() => {
    const request = { code, lang };
    if (initial) {
      result = { ...request, html: initial };
      return;
    }
    if (!needsAsyncHighlight(request.code, request.lang)) {
      result = undefined;
      return;
    }
    let current = true;
    const run = () => {
      void highlight(request.code, request.lang).then((html) => {
        if (current) result = { ...request, html: html && wrap ? breakable(html) : html };
      });
    };
    const target = host?.parentElement ?? host;
    const stop = target ? observeVisible(target, run) : (run(), () => {});
    return () => {
      current = false;
      stop();
    };
  });
  const html = $derived(
    (result && result.code === code && result.lang === lang ? result.html : undefined) ?? initial,
  );
</script>

<span bind:this={host}>
  {#if html}
    {@html html}
  {:else if wrap}
    {#each code.split(/(?<=\/)/) as part, i (i)}{part}<wbr />{/each}
  {:else}
    {code}
  {/if}
</span>
