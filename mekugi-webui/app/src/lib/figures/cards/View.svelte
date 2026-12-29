<script lang="ts">
  import type { Model } from "./model";
  import Links from "./Links.svelte";
  let { model, preview }: { model: Model; preview: boolean } = $props();
  const images = $derived(model.layout === "profile" || model.items.some((item) => item.thumbnail));
</script>

<div class="@container">
  <div
    class="cards"
    class:compare={model.layout === "compare"}
    class:profile={model.layout === "profile"}
  >
    {#each model.items as item, i (i)}
      <article>
        {#if images}
          <div
            class="preview grid place-items-center overflow-hidden rounded-lg bg-raised text-muted"
          >
            {#if item.thumbnail}
              <img
                class="size-full object-contain"
                src={item.thumbnail.data}
                alt={item.thumbnail.alt}
              />
            {:else}
              <span class="p-1 text-center text-xs">No preview</span>
            {/if}
          </div>
        {/if}
        <div class="flex min-w-0 flex-1 flex-col gap-1.5">
          <h3 class="text-base font-semibold">
            {item.title}
            {#if item.badge}<span
                class="inline-block max-w-full rounded-full bg-positive/10 px-2 text-sm font-medium text-positive"
                >{item.badge}</span
              >{/if}
          </h3>
          {#if item.headline}<p class="text-2xl font-semibold tabular-nums">{item.headline}</p>{/if}
          {#if item.metadata?.length}<p class="text-muted">{item.metadata.join(" · ")}</p>{/if}
          {#if item.description}<p class="leading-relaxed">{item.description}</p>{/if}
          {#if item.facts?.length}
            <dl class="mt-1 space-y-2">
              {#each item.facts as fact, j (j)}
                <div>
                  <dt class="font-medium">{fact.label}</dt>
                  <dd class="text-muted">{fact.value}</dd>
                </div>
              {/each}
            </dl>
          {/if}
          {#if item.links?.length}<div class="mt-auto">
              <Links links={item.links} {preview} />
            </div>{/if}
        </div>
      </article>
    {/each}
  </div>
</div>

<style>
  .cards {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
  }
  article {
    display: flex;
    gap: 1rem;
    padding-block: 0.75rem;
  }
  .cards:not(.compare) article + article {
    border-top: 1px solid var(--border);
  }
  .preview {
    width: min(28%, 9rem);
    aspect-ratio: 4/3;
    align-self: flex-start;
  }
  .profile .preview {
    order: 1;
    width: min(32%, 13rem);
  }
  .compare {
    gap: 0.75rem;
  }
  .compare article {
    flex-direction: column;
    background: var(--surface);
    border-radius: 0.75rem;
    padding: 1rem;
  }
  .compare .preview {
    width: 100%;
  }
  @container (width >= 440px) {
    .compare:has(article:nth-child(2)) {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }
  @container (width >= 640px) {
    .compare:has(article:nth-child(3)) {
      grid-template-columns: repeat(3, minmax(0, 1fr));
    }
  }
  @container (width < 360px) {
    .profile article {
      flex-direction: column;
    }
    .profile .preview {
      order: 0;
      width: 100%;
    }
  }
</style>
