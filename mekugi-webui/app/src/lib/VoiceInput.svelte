<script lang="ts">
  import { shortcuts } from "./shortcuts.svelte";
  import { onMount } from "svelte";
  import Loader from "@lucide/svelte/icons/loader-circle";
  import ArrowUp from "@lucide/svelte/icons/arrow-up";
  import { waveformBars, type VoiceControls } from "./dictation.svelte";
  import Button from "./ui/Button.svelte";
  import { composerText } from "./ui/styles";

  let {
    speech,
    draft,
    offset,
    sendable,
  }: {
    speech: VoiceControls;
    draft: string;
    offset: number;
    sendable: boolean;
  } = $props();

  let controls: HTMLDivElement;
  let preview = $state<HTMLDivElement>();
  const recording = $derived(speech.phase === "recording");
  const status = $derived(
    speech.agyStarting
      ? "Starting AGY server…"
      : recording
        ? "Recording"
        : speech.phase === "connecting"
          ? "Connecting microphone"
          : "Finishing dictation",
  );
  const time = $derived(
    `${Math.floor(speech.seconds / 60)}:${String(speech.seconds % 60).padStart(2, "0")}`,
  );

  onMount(() => controls.focus({ preventScroll: true }));
  $effect(() => {
    if (preview && speech.text) preview.scrollTop = preview.scrollHeight;
  });

  function edit(node: HTMLTextAreaElement) {
    speech.editor = node;
    node.value = speech.text;
    node.focus({ preventScroll: true });
    node.setSelectionRange(node.value.length, node.value.length);
    return {
      destroy: () => {
        speech.editor = undefined;
      },
    };
  }

  function key(event: KeyboardEvent) {
    if (event.isComposing) return;
    if (!(event.target instanceof Node) || !controls.contains(event.target)) return;
    if (event.key === "Escape") speech.cancel();
    else if (event.key === "Enter" && event.target === controls) speech.stop();
    else return;
    event.preventDefault();
    event.stopPropagation();
  }
</script>

<svelte:window onkeydowncapture={key} />

<div
  class="voice rounded-[1.625rem] border border-composer-edge bg-composer shadow-composer outline-none max-sm:rounded-[1.875rem]"
  bind:this={controls}
  role="group"
  aria-label="Dictation"
  tabindex="-1"
>
  {#if speech.phase === "editing"}
    <div class="mt-3">
      <textarea
        use:edit
        aria-label="Edit dictation"
        dir="auto"
        class={[composerText, "min-h-12 rounded-control text-base focus-visible:outline-accent"]}
        oncompositionstart={() => (speech.composing = true)}
        oncompositionend={() => {
          speech.composing = false;
          speech.finish();
        }}></textarea>
    </div>
  {:else if draft || speech.text}
    <div
      class="mx-5 mt-3 max-h-[min(25dvh,5.5rem)] overflow-y-auto text-base leading-[1.375rem] wrap-anywhere whitespace-pre-wrap text-ink"
      bind:this={preview}
      dir="auto"
    >
      {draft.slice(0, offset)}<span class="partial">{speech.text}</span>{draft.slice(offset)}
    </div>
  {/if}
  <div class="flex items-center gap-2 p-2">
    <Button
      shape="round"
      size="lg"
      icon="close"
      label="Cancel dictation"
      tooltip
      onclick={() => speech.cancel()}
    />
    <span
      class={speech.agyStarting ? "text-body text-ink max-sm:max-w-24" : "sr-only"}
      role="status">{status}</span
    >
    <div
      class="wave mx-2 flex h-8 min-w-0 flex-1 items-center justify-end gap-[3px] overflow-hidden max-sm:mx-1"
      aria-hidden="true"
    >
      {#each Array(waveformBars) as _, i}
        {@const level = speech.levels[i + speech.levels.length - waveformBars] ?? 0}
        <span
          class="h-[27px] w-0.5 shrink-0 origin-center rounded-full bg-current will-change-transform motion-safe:transition-transform motion-safe:duration-100"
          style:transform={`scaleY(${(2 + level * 25) / 27})`}
          style:opacity={level ? 0.95 : 0.4}
        ></span>
      {/each}
    </div>
    <span class="mr-1 text-body font-medium text-muted tabular-nums" role="timer">{time}</span>
    <Button
      shape="round"
      size="lg"
      variant="danger"
      icon={recording ? "stop" : undefined}
      label="Stop dictation"
      title={recording ? "Stop and edit" : status}
      aria-keyshortcuts={recording ? shortcuts.keys("Dictate") : undefined}
      tooltip
      disabled={!recording}
      onclick={() => speech.stop()}
    >
      {#if !recording}
        <Loader aria-hidden="true" class="size-4 motion-safe:animate-spin" />
      {/if}
    </Button>
    <Button
      shape="round"
      size="lg"
      variant="primary"
      label="Send dictation"
      tooltip
      disabled={!recording || !sendable}
      onclick={() => speech.stop(true)}
    >
      <ArrowUp class="size-5" aria-hidden="true" strokeWidth={2} />
    </Button>
  </div>
</div>

<style>
  .wave {
    mask-image: linear-gradient(90deg, transparent, black 10%, black 97%, transparent);
  }
  .partial::after {
    content: "";
    border-inline-end: 2px solid var(--accent);
    margin-inline-start: 2px;
  }
  @media (prefers-reduced-motion: no-preference) {
    .voice {
      animation: reveal 150ms ease-out;
    }
    @keyframes reveal {
      from {
        opacity: 0;
        transform: translateY(3px);
      }
    }
  }
</style>
