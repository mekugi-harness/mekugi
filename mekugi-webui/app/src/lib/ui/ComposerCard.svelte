<script lang="ts">
  import { tick, type Snippet } from "svelte";
  import type { VoiceControls } from "../dictation.svelte";
  import VoiceInput from "../VoiceInput.svelte";
  import Alert from "./Alert.svelte";
  import * as InputGroup from "./input-group";

  // Prompt Input's shared frame; draft, attachment and submission ownership
  // stays with the composer rather than a separate chat transport.
  let {
    speech,
    draft,
    offset,
    sendable,
    focus,
    accepts,
    onfiles,
    onsubmit,
    invalid = false,
    shell = false,
    children,
  }: {
    speech: VoiceControls;
    draft: string;
    offset: number;
    sendable: boolean;
    focus: () => void;
    accepts: boolean;
    onfiles: (files: FileList) => void;
    onsubmit: () => void;
    invalid?: boolean;
    shell?: boolean;
    children: Snippet;
  } = $props();
  let dragging = $state(false);
  const speaking = $derived(!!speech.phase);
  $effect(() => {
    if (speaking)
      return () => {
        void tick().then(focus);
      };
  });

  function toggleDictation(event: KeyboardEvent) {
    if (
      event.key !== " " ||
      !event.ctrlKey ||
      !event.shiftKey ||
      event.metaKey ||
      event.altKey ||
      event.defaultPrevented ||
      event.isComposing ||
      event.keyCode === 229 ||
      !speech.available
    )
      return;

    event.preventDefault();
    event.stopPropagation();
    if (event.repeat) return;
    if (!speech.phase) speech.start();
    else if (speech.phase === "recording") speech.stop();
  }

  const hasFiles = (event: DragEvent) => event.dataTransfer?.types.includes("Files") ?? false;
</script>

<form
  data-slot="prompt-input"
  onfocusin={(event) => {
    if (event.target instanceof HTMLElement && event.target.isContentEditable) speech.prewarm();
  }}
  onkeydowncapture={toggleDictation}
  onsubmit={(event) => {
    event.preventDefault();
    if (!speech.phase) onsubmit();
  }}
  ondragover={(event) => {
    if (!hasFiles(event) || !accepts || speech.phase) return;
    event.preventDefault();
    dragging = true;
  }}
  ondragleave={(event) => {
    if (!(event.currentTarget as HTMLElement).contains(event.relatedTarget as Node))
      dragging = false;
  }}
  ondrop={(event) => {
    if (!hasFiles(event) || !accepts || speech.phase) return;
    event.preventDefault();
    dragging = false;
    if (event.dataTransfer?.files) onfiles(event.dataTransfer.files);
  }}
>
  {#if speech.error}<Alert class="mb-2">{speech.error}</Alert>{/if}
  {#if speech.phase}
    <VoiceInput {speech} {draft} {offset} {sendable} />
  {/if}
  <!-- Preserve the editor selection, undo history and attachment tray while speaking. -->
  <InputGroup.Root
    class={[
      "h-auto flex-col items-stretch rounded-composer border-composer-edge bg-composer shadow-composer transition-[border-color,box-shadow] duration-150",
      speech.phase && "hidden",
      dragging
        ? "border-dashed border-accent bg-accent-tint shadow-none"
        : (shell || invalid) && "border-negative",
    ]}
  >
    {@render children()}
  </InputGroup.Root>
</form>
