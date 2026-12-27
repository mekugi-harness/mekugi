<script lang="ts" module>
  import Keyboard from "@lucide/svelte/icons/keyboard";
  import Palette from "@lucide/svelte/icons/palette";
  import MessageSquare from "@lucide/svelte/icons/message-square";
  import Monitor from "@lucide/svelte/icons/monitor";
  import Sparkles from "@lucide/svelte/icons/sparkles";
  import type { Machine } from "./hub.svelte";
  import { provideSettings, useSettings, type SettingsPage } from "./settings-context";

  const sections = [
    { name: "Appearance", icon: Palette, group: "Preferences" },
    { name: "Conversation", icon: MessageSquare, group: null },
    { name: "Shortcuts", icon: Keyboard, group: null },
    { name: "Machines", icon: Monitor, group: "Connections" },
    { name: "Agents", icon: Sparkles, group: null },
  ] as const;
  export { provideSettings, useSettings, type SettingsPage };
</script>

<script lang="ts">
  import Keycaps from "./ui/Keycaps.svelte";
  import { tick, untrack } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import MachineSettings from "./MachineSettings.svelte";
  import AgentSettings from "./AgentSettings.svelte";
  import DisplaySettings from "./DisplaySettings.svelte";
  import { appearance } from "./theme.svelte";
  import { preferences } from "./preferences.svelte";
  import { actions, shortcuts, type Action } from "./shortcuts.svelte";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import * as Dialog from "./ui/dialog";
  import Icon from "./ui/Icon.svelte";
  import "./ui/rail.css";

  let {
    initial,
    focus,
    onclose,
  }: {
    initial?: SettingsPage;
    focus?: Machine;
    onclose: () => void;
  } = $props();

  const desktop = new MediaQuery("(min-width: 48rem)");
  let selected = $state(untrack(() => initial ?? (desktop.current ? "Appearance" : undefined)));
  let recovery = $state.raw(untrack(() => focus));
  const page = $derived(selected ?? (desktop.current ? "Appearance" : undefined));
  let content = $state<HTMLDivElement | null>(null);

  // A virtual keyboard can shrink the visible viewport without changing dvh.
  $effect(() => {
    const viewport = window.visualViewport;
    const sheet = content;
    if (desktop.current || !viewport || !sheet) return;
    const resize = () => {
      sheet.style.bottom = Math.max(0, innerHeight - viewport.height - viewport.offsetTop) + "px";
      sheet.style.maxHeight = Math.min(innerHeight * 0.92, viewport.height * 0.92) + "px";
    };
    resize();
    viewport.addEventListener("resize", resize);
    viewport.addEventListener("scroll", resize);
    return () => {
      viewport.removeEventListener("resize", resize);
      viewport.removeEventListener("scroll", resize);
      sheet.style.removeProperty("bottom");
      sheet.style.removeProperty("max-height");
    };
  });

  async function navigate(next?: SettingsPage) {
    const previous = page;
    if (next === previous) return;
    selected = next;
    recovery = undefined;
    await tick();
    if (desktop.current) return;
    content
      ?.querySelector<HTMLElement>(next ? "[data-back]" : `[data-page="${previous}"]`)
      ?.focus();
  }

  function initialFocus(event: Event) {
    event.preventDefault();
    (
      content?.querySelector<HTMLElement>(
        "[data-first],input:not([type=hidden]):not([type=checkbox])",
      ) ??
      content?.querySelector<HTMLElement>(
        desktop.current ? "[aria-current=page]" : page ? "[data-back]" : "[data-page]",
      ) ??
      content
    )?.focus();
  }

  let recording = $state<Action>();
  let conflict = $state<string>();

  function stopRecording() {
    recording = undefined;
    conflict = undefined;
  }

  function guardShortcuts(event: KeyboardEvent) {
    if (recording && event.key !== "Tab") {
      event.preventDefault();
      event.stopPropagation();
      if (event.key === "Escape") return stopRecording();
      if (event.repeat || ["Control", "Shift", "Alt", "Meta"].includes(event.key)) return;
      conflict = shortcuts.assign(recording, event);
      if (!conflict) stopRecording();
    } else if (shortcuts.match(event)) {
      event.preventDefault();
      event.stopPropagation();
    }
  }
</script>

<svelte:window onkeydowncapture={guardShortcuts} />

<Dialog.Root
  open
  onOpenChange={(open) => {
    if (!open) onclose();
  }}
>
  <Dialog.Content
    bind:ref={content}
    showCloseButton={false}
    aria-describedby={undefined}
    onOpenAutoFocus={initialFocus}
    onCloseAutoFocus={(e) => e.preventDefault()}
    onInteractOutside={(e) => e.preventDefault()}
    class="settings-sheet flex h-[min(41rem,84dvh)] w-[min(62.5rem,calc(100vw-4rem))] overflow-hidden rounded-[0.9375rem] border border-(--mk-edge) bg-popover p-0 text-body text-ink ring-0 max-md:top-auto max-md:bottom-0 max-md:h-auto max-md:max-h-[92dvh] max-md:w-[min(36rem,100vw)] max-md:translate-y-0 max-md:rounded-b-none max-md:border-b-0 max-md:pb-[max(0.8rem,env(safe-area-inset-bottom))]"
  >
    <Dialog.Title class="sr-only">Settings</Dialog.Title>
    <nav
      aria-label="Settings categories"
      class={[
        "navigation-rail navigation-divider w-full min-h-0 min-w-0 shrink-0 overflow-y-auto overscroll-contain pb-5 md:w-52 md:border-r",
        page && "max-md:hidden",
      ]}
    >
      <div
        class="navigation-crown sticky top-0 z-10 flex min-h-14 items-center justify-between border-b bg-inherit px-5 max-md:pr-3"
      >
        <span aria-hidden="true" class="text-base font-[540]">Settings</span>
        {#if !desktop.current}<Button
            icon="close"
            variant="quiet"
            label="Close dialog"
            onclick={onclose}
          />{/if}
      </div>
      <div class="grid px-[0.65rem] pt-4 max-md:pt-3">
        {#each sections as section, index (section.name)}
          {#if section.group}
            <div
              aria-hidden="true"
              class="mb-1 px-2.5 text-small leading-[1.125rem] text-muted"
              class:mt-5={index > 0}
            >
              {section.group}
            </div>
          {/if}
          {@const active = page === section.name}
          <button
            type="button"
            data-page={section.name}
            aria-current={active ? "page" : undefined}
            class="navigation-row group flex min-h-9 w-full items-center gap-2.5 rounded-control px-2.5 text-left font-[460] text-(--mk-ink) transition-colors aria-[current=page]:font-[530] aria-[current=page]:text-ink max-md:min-h-11 pointer-coarse:min-h-11"
            onclick={() => navigate(section.name)}
          >
            <span
              class="grid size-[1.0625rem] shrink-0 place-items-center text-muted group-aria-[current=page]:text-ink"
            >
              <section.icon aria-hidden="true" strokeWidth={1.65} class="size-full" />
            </span>
            <span class="min-w-0 break-words">{section.name}</span>
            <span class="ml-auto -rotate-90 text-muted md:hidden"
              ><Icon name="chevron" size={14} /></span
            >
          </button>
        {/each}
      </div>
    </nav>
    {#if page}
      <div class="flex min-h-0 min-w-0 flex-1 flex-col">
        <header
          class="flex min-h-14 shrink-0 items-center gap-2 border-b border-rule pr-3 pl-6 max-md:px-2"
        >
          {#if !desktop.current}<Button
              data-back
              variant="quiet"
              icon="left"
              label="Back to settings"
              onclick={() => navigate()}
            />{/if}
          <span aria-hidden="true" class="text-muted max-md:hidden">Settings &nbsp;/</span>
          <h2 class="flex-1 text-base font-[540]" aria-live="polite">{page}</h2>
          <Button icon="close" variant="quiet" label="Close dialog" onclick={onclose} />
        </header>
        {#key page}
          <div
            class="min-h-0 flex-1 overflow-y-auto overscroll-contain max-md:flex-auto md:bg-[color-mix(in_srgb,var(--mk-plane)_46%,var(--mk-menu))]"
          >
            <div
              class="mx-auto grid max-w-[38.75rem] grid-cols-1 gap-5 px-4 py-[1.35rem] max-md:gap-4 max-md:py-4"
            >
              {#if page === "Shortcuts"}
                <div class="grid gap-2">
                  {#each actions as action}
                    <div class="flex items-center justify-between gap-2">
                      <span>{action}</span>
                      <Button
                        variant="quiet"
                        label={"Change shortcut for " + action}
                        aria-keyshortcuts={shortcuts.keys(action)}
                        aria-pressed={recording === action}
                        onclick={() => {
                          if (recording === action) stopRecording();
                          else recording = action;
                        }}
                        onblur={stopRecording}
                      >
                        {#if recording === action}
                          Press keys…
                        {:else}
                          <Keycaps binding={shortcuts.bindings[action]} />
                        {/if}
                      </Button>
                    </div>
                  {/each}
                  {#if conflict || shortcuts.error}<Alert>{conflict || shortcuts.error}</Alert>{/if}
                  <Button variant="quiet" class="justify-self-end" onclick={() => shortcuts.reset()}
                    >Reset shortcuts</Button
                  >
                </div>
              {:else if page === "Machines"}
                <MachineSettings focus={recovery} {onclose} />
              {:else if page === "Agents"}
                <AgentSettings />
              {:else}
                <DisplaySettings appearancePage={page === "Appearance"} />
                {#if page === "Appearance" && appearance.storageError}
                  <p role="status" class="text-muted">{appearance.storageError}</p>
                {/if}
                {#if preferences.storageError}
                  <p role="status" class="text-muted">{preferences.storageError}</p>
                {/if}
              {/if}
            </div>
          </div>
        {/key}
      </div>
    {/if}
  </Dialog.Content>
</Dialog.Root>
