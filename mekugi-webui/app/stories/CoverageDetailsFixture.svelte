<script lang="ts">
  import { onMount } from "svelte";
  import DetailsPanel from "../src/lib/DetailsPanel.svelte";
  import type { DetailLink } from "../src/lib/detail-link";
  import { Machine } from "../src/lib/hub.svelte";
  import type { Entry, ThreadItem } from "../src/lib/protocol";
  import { Stream, streams } from "../src/lib/stream.svelte";

  let {
    item,
    fileState,
    line = 2,
    unavailableAttachment = false,
  }: {
    item?: ThreadItem;
    fileState?: "ready" | "loading" | "error";
    line?: number;
    unavailableAttachment?: boolean;
  } = $props();

  const machine = new Machine(
    "Studio laptop",
    "https://studio.example.invalid",
    "fixture",
    "details",
  );
  const stream = new Stream();
  let mounted = $state(false);
  const entry: Entry = $derived({
    position: 1,
    seq: 1,
    content: item ? { turnId: "turn", itemId: item.id } : undefined,
    kind: unavailableAttachment ? "attachments" : undefined,
  });
  const link: DetailLink | undefined = $derived(
    fileState
      ? {
          kind: "file",
          path: "/work/mekugi/reconnect.ts",
          label: "reconnect.ts",
          range: { first: line, last: line },
        }
      : undefined,
  );

  // Seed the output of the owner's resource read. No connector or network starts.
  stream.readContent = async () => ({ item });
  let resource: typeof machine.resource = async <T>() => {
    if (fileState === "loading") return new Promise<T>(() => {});
    if (fileState === "error") throw new Error("The file is no longer available.");
    return {
      text: "const machine = active;\nconst visible = next ?? previous;\nreturn visible;\n",
    } as T;
  };
  machine.resource = resource;
  onMount(() => {
    const previous = streams.current;
    streams.current = stream;
    mounted = true;
    return () => {
      streams.current = previous;
    };
  });
</script>

<div class="h-[min(65dvh,42rem)] max-w-[48rem] bg-surface">
  {#if mounted}
    <DetailsPanel {machine} {entry} {link} thread="preview" onclose={() => {}} />
  {/if}
</div>
