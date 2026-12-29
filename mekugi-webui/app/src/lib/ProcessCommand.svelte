<script lang="ts">
  import { autoUpdate } from "@floating-ui/dom";
  import Code from "./Code.svelte";
  import { observeOverflow } from "./overflow";
  import { newIdentity } from "./transport";
  import { beside } from "./ui/place";
  import { floating } from "./ui/styles";

  // A running command's first line, highlighted as shell. Hovering, focusing
  // or pressing it shows the whole command above the composer, where it can
  // be read and selected. Escape, or leaving both the command and the
  // command shown, hides it; a pressed or focused command keeps it until
  // focus moves on.
  let { command }: { command: string } = $props();

  const id = `command-${newIdentity()}`;
  const width = 560;
  const line = $derived(command.split("\n")[0]);
  const multiline = $derived(command.replace(/\n$/, "").includes("\n"));
  let clipped = $state(false);
  const disclosure = $derived(multiline || clipped);
  const measure = (node: HTMLElement) => {
    void line;
    return observeOverflow(node, (value) => (clipped = value));
  };
  let anchor = $state<HTMLElement>();
  let tip = $state<HTMLElement>();
  let place = $state("");
  let timer: ReturnType<typeof setTimeout> | undefined;

  // The popover's own state: its toggle event arrives after the change.
  const showing = () => !!tip?.matches(":popover-open");
  function show() {
    clearTimeout(timer);
    if (!anchor || !tip || !tip.isConnected || !tip.showPopover || showing()) return;
    place = beside(anchor, Math.min(width, innerWidth - 16));
    try {
      tip.showPopover();
    } catch (error) {
      if (!(error instanceof DOMException && error.name === "InvalidStateError")) throw error;
    }
  }
  // The pointer may cross the gap onto the command shown without hiding it.
  function hide(delay = 120) {
    clearTimeout(timer);
    timer = setTimeout(() => {
      if (!tip?.isConnected || !tip.hidePopover || !showing()) return;
      try {
        tip.hidePopover();
      } catch (error) {
        if (!(error instanceof DOMException && error.name === "InvalidStateError")) throw error;
      }
    }, delay);
  }
  // Leaving with the pointer hides only what hovering showed.
  const leave = () => anchor?.matches(":focus") || hide();

  // While shown, the command follows its button through scrolling, resizing
  // and layout changes, and Escape hides it wherever focus is, before the
  // page's own Escape handlers act. Observe layout shifts (e.g. composer
  // growth) without measuring an idle button on every animation frame.
  let open = $state(false);
  function onkeydown(event: KeyboardEvent) {
    if (event.key !== "Escape" || event.defaultPrevented || !showing()) return;
    event.preventDefault();
    hide(0);
  }
  $effect(() => {
    if (!disclosure) {
      clearTimeout(timer);
      open = false;
    }
  });
  $effect(() => () => clearTimeout(timer));
  $effect(() => {
    if (!open || !anchor || !tip) return;
    const button = anchor;
    const stop = autoUpdate(button, tip, () => {
      place = beside(button, Math.min(width, innerWidth - 16));
    });
    addEventListener("keydown", onkeydown, true);
    return () => {
      stop();
      removeEventListener("keydown", onkeydown, true);
    };
  });
</script>

<div class="relative block w-full min-w-0 text-small">
  {#if disclosure}
    <button
      bind:this={anchor}
      type="button"
      class="absolute inset-0 rounded-chip"
      aria-label={multiline ? `${line} …` : line}
      aria-describedby={id}
      onmouseenter={show}
      onmouseleave={leave}
      onfocus={show}
      onblur={() => tip?.matches(":hover") || hide()}
      onclick={show}
    ></button>
    <div
      bind:this={tip}
      {id}
      popover="manual"
      role="tooltip"
      class="fixed inset-auto m-0 max-h-[min(var(--room),320px)] w-max max-w-[min(560px,calc(100vw-16px))] overflow-auto px-3 py-2 {floating}"
      style={place}
      onmouseenter={show}
      onmouseleave={leave}
      ontoggle={(event) => (open = (event as ToggleEvent).newState === "open")}
    >
      <pre class="text-small leading-[18px] whitespace-pre-wrap wrap-anywhere"><Code
          code={command}
          lang="bash"
        /></pre>
    </div>
  {/if}
  <code
    class={[
      "relative block overflow-hidden text-ellipsis whitespace-pre",
      disclosure && "pointer-events-none",
    ]}
    aria-hidden={disclosure || undefined}
    {@attach measure}
    ><Code code={line} lang="bash" />{#if multiline}<span class="text-muted">{" …"}</span
      >{/if}</code
  >
</div>
