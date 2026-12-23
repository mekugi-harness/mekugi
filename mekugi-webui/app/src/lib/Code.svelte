<script lang="ts">
  import { breakable, cachedHighlight, highlight, observeVisible } from "./highlight";

  // Code text, highlighted once near the viewport and its grammar has loaded.
  // Until then, or when lang names no known grammar, it is plain text. wrap
  // lets paths break after a separator for code shown inline.
  let { code, lang, wrap = false }: { code: string; lang?: string; wrap?: boolean } = $props();

  let host = $state<HTMLSpanElement>();
  let result = $state<{ code: string; lang?: string; html?: string }>();
  $effect(() => {
    const request = { code, lang };
    const cached = cachedHighlight(request.code, request.lang, wrap);
    if (cached) {
      result = { ...request, html: cached };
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
    (result && result.code === code && result.lang === lang ? result.html : undefined) ??
      cachedHighlight(code, lang, wrap),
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
