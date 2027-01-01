<script lang="ts">
  import { untrack } from "svelte";
  import AgentName from "./AgentName.svelte";
  import DiffView from "./DiffView.svelte";
  import ResponseCopy from "./ResponseCopy.svelte";
  import type { ReadReview, ReviewedFile } from "./protocol";
  import { errorText } from "./transport";
  import Button from "./ui/Button.svelte";
  import Alert from "./ui/Alert.svelte";
  import { Skeleton } from "./ui/skeleton";

  let {
    file,
    workspace,
    readReview,
    show = false,
    flush = false,
  }: {
    file: ReviewedFile;
    workspace: string;
    readReview?: ReadReview;
    show?: boolean;
    flush?: boolean;
  } = $props();
  let captures = $state.raw<ReviewedFile[]>();
  let failure = $state<string>();
  let retry = $state(0);
  const identity = $derived(
    JSON.stringify([file.path, file.origins.map((origin) => origin.Change)]),
  );
  $effect(() => {
    if (!show || !readReview) return;
    void identity;
    void retry;
    const controller = new AbortController();
    const signal = controller.signal;
    const read = readReview;
    failure = undefined;
    captures = undefined;
    untrack(() => {
      const ids = file.origins.map((origin) => origin.Change);
      void read(ids, signal, undefined, file.path)
        .then((page) => {
          if (signal.aborted) return;
          if (
            page.files.length !== ids.length ||
            page.files.some((patch, index) => patch.origins[0]?.Change !== ids[index])
          )
            throw new Error("Original edits unavailable.");
          captures = page.files;
        })
        .catch((err) => {
          if (!signal.aborted) failure = errorText(err);
        });
    });
    return () => controller.abort();
  });
</script>

{#if !show || !file.origins.length || !readReview}
  {#if file.status === "="}
    <p class={[flush ? "px-2.5 py-2" : "mt-1.5", "text-small text-muted"]}>No net change.</p>
  {:else}
    <DiffView file={file.diff} {workspace} {flush} />
  {/if}
{:else if failure}
  <div class={[flush && "p-2"]}>
    <Alert>{failure}<Button variant="quiet" size="sm" onclick={() => retry++}>Retry</Button></Alert>
  </div>
{:else if captures}
  <ol class={["grid grid-cols-1", flush ? "gap-2" : "gap-3"]}>
    {#each captures as capture}
      {@const origin = capture.origins[0]}
      <li>
        {#if origin}
          <div
            class={[
              "flex flex-wrap items-center gap-x-2 text-small text-muted",
              flush && "px-2.5 py-1",
            ]}
          >
            <code class="text-ink">{origin.Change}</code>
            <ResponseCopy
              variant="inline"
              text={origin.Change}
              label={"Copy " + origin.Change}
              copied="Change ID copied."
            />
            {#if origin.Caller}<AgentName name={origin.Caller} current="" quiet />{/if}
            <span>{origin.Source}</span>
          </div>
        {/if}
        <DiffView file={capture.diff} {workspace} {flush} />
      </li>
    {/each}
  </ol>
{:else}
  <div class={[flush && "p-2"]}>
    <Skeleton class="h-10 bg-active" />
  </div>
{/if}
