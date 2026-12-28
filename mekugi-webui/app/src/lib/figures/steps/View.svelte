<script lang="ts">
  import ArrowDown from "@lucide/svelte/icons/arrow-down";
  import Code from "../../Code.svelte";
  import ResponseCopy from "../../ResponseCopy.svelte";
  import { codeBlock } from "../../ui/styles";
  import type { Model } from "./model";
  let { model, preview }: { model: Model; preview: boolean } = $props();
  const ink = {
    neutral: "text-muted",
    info: "text-accent-ink",
    success: "text-positive",
    warning: "text-warning-ink",
    error: "text-negative-ink",
  };
</script>

<ol>
  {#each model.items as step, i (i)}
    <li class="min-w-0">
      {#if i}<ArrowDown aria-hidden="true" size={16} class="mx-auto my-2 text-muted" />{/if}
      <div class="mb-1 flex items-center gap-2">
        <span class="min-w-0 flex-1 font-medium text-ink"
          >{i + 1}. {step.title}
          {#if step.tone && step.tone !== "neutral"}
            <span class={["ml-1 text-xs uppercase", ink[step.tone]]}>{step.tone}</span>
          {/if}
        </span>
        {#if step.code && !preview}
          <div class="flex max-w-[50%] flex-wrap justify-end">
            <ResponseCopy variant="code" text={step.code} />
          </div>
        {/if}
      </div>
      {#if step.text}<p class="mb-1 whitespace-pre-wrap">{step.text}</p>{/if}
      {#if step.code || step.diagnostic}
        <div class={codeBlock}>
          {#if step.code}<pre class="p-3 whitespace-pre-wrap [overflow-wrap:anywhere]"><code
                ><Code code={step.code} lang="bash" /></code
              ></pre>{/if}
          {#if step.diagnostic}
            <p
              class={[
                "flex gap-2 px-3 py-2 font-sans text-sm whitespace-pre-wrap",
                ink[step.tone ?? "neutral"],
              ]}
            >
              <strong>!</strong><span class="min-w-0">{step.diagnostic}</span>
            </p>
          {/if}
        </div>
      {/if}
    </li>
  {/each}
</ol>
