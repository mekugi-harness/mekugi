<script lang="ts">
  import type { Model, Reading } from "./model";
  let { model }: { model: Model } = $props();
  const tones = { neutral: "text-ink", favorable: "text-positive", unfavorable: "text-negative" };
  const colors = ["bg-accent", "bg-muted", "bg-ink", "bg-accent/70", "bg-muted/70", "bg-ink/70"];
</script>

{#snippet amount(item: Reading, headline = false)}
  <div class="tabular-nums">
    <strong class={[tones[item.fact], headline ? "text-2xl" : "font-medium"]}>{item.display}</strong
    >
    {#if item.display !== item.exact}<span class="text-muted"> ({item.exact})</span>{/if}
    {#if item.fact !== "neutral"}<span class="block text-xs capitalize text-muted">{item.fact}</span
      >{/if}
  </div>
{/snippet}
{#if model.kind === "invalid"}
  <p class="text-muted">Invalid measurement data</p>
{:else if model.kind === "metrics"}
  <dl
    class="grid gap-3"
    style:grid-template-columns={model.cards
      ? "repeat(auto-fit,minmax(min(100%,13rem),1fr))"
      : "repeat(auto-fit,minmax(min(100%,6rem),1fr))"}
  >
    {#each model.items as item, i (i)}
      <div class={["flex min-w-0 flex-col gap-1", model.cards && "rounded-lg bg-raised p-3"]}>
        <dt class="text-muted">{item.label}</dt>
        <dd class="flex grow flex-col gap-2">
          {@render amount(item, true)}
          {#if item.detail}<p>{item.detail}</p>{/if}
          {#if item.meter !== undefined}
            <div aria-hidden="true" class="mt-auto h-2 overflow-hidden rounded bg-border">
              <div class="h-full bg-accent" style:width={item.meter + "%"}></div>
            </div>
          {/if}
        </dd>
      </div>
    {/each}
  </dl>
{:else if model.kind === "bar"}
  <div class="space-y-3">
    {#each model.items as item, i (i)}
      {@const width = model.peak
        ? (Math.abs(item.value) / model.peak) * (model.origin === 50 ? 50 : 100)
        : 0}
      <div>
        {#if item.group}<h4 class="mb-1 pt-1 font-semibold">{item.group}</h4>{/if}
        <div class="mb-1 flex items-baseline justify-between gap-2">
          <span>{item.label}</span>
          <div class="text-right">{@render amount(item)}</div>
        </div>
        <div aria-hidden="true" class="relative h-2.5 overflow-hidden rounded-sm bg-border/60">
          <div
            class={[
              "absolute h-full",
              item.fact === "neutral"
                ? colors[item.series ?? 0]
                : item.fact === "favorable"
                  ? "bg-positive"
                  : "bg-negative",
            ]}
            style:left={model.origin - (item.value < 0 ? width : 0) + "%"}
            style:width={width + "%"}
          ></div>
          {#if model.origin === 50}<div class="absolute left-1/2 h-full w-px bg-ink"></div>{/if}
        </div>
      </div>
    {/each}
  </div>
{:else}
  {#each model.items as item, i (i)}
    <section class="border-b border-border py-3 first:pt-0 last:border-0 last:pb-0">
      <h4 class="mb-2 font-semibold">{item.label}</h4>
      <dl
        class="grid gap-x-4 gap-y-2 [grid-template-columns:repeat(auto-fit,minmax(min(100%,7rem),1fr))]"
      >
        {#each model.criteria as criterion, j (j)}
          {@const score = item.scores[j]}
          <div>
            <dt class="text-muted">{criterion}</dt>
            <dd class="flex items-center gap-2 tabular-nums">
              {#if score === null}Missing{:else}
                <div class="flex grow gap-0.5" aria-hidden="true">
                  {#each Array(model.max) as _, k (k)}
                    <span class={["h-2.5 grow rounded-xs", k < score ? "bg-accent" : "bg-border"]}
                    ></span>
                  {/each}
                </div>
                {score}/{model.max}
              {/if}
            </dd>
          </div>
        {/each}
      </dl>
    </section>
  {/each}
{/if}
