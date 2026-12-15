<script lang="ts" module>
  import { createContext } from "svelte";
  import type { Machine } from "./hub.svelte";

  const sections = [
    { name: "Appearance", icon: "sun", group: "Preferences" },
    { name: "Conversation", icon: "sliders", group: null },
    { name: "Machines", icon: "server", group: "Connections" },
  ] as const;
  export type SettingsPage = (typeof sections)[number]["name"];
  export const [useSettings, provideSettings] =
    createContext<(page?: SettingsPage, focus?: Machine, trigger?: HTMLElement) => void>();
</script>

<script lang="ts">
  import { tick, untrack } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import MachineSettings from "./MachineSettings.svelte";
  import DisplaySettings from "./DisplaySettings.svelte";
  import { appearance } from "./theme.svelte";
  import { preferences } from "./preferences.svelte";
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

  // The mounted conversation's global view shortcuts must not act through this dialog.
  function guardShortcuts(event: KeyboardEvent) {
    if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
    const key = event.key.toLowerCase();
    if (event.shiftKey ? key === "h" || key === "d" : key === "." || key === "k" || key === "\\") {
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
    class="settings-sheet flex h-[min(41rem,86dvh)] w-[min(62.5rem,calc(100vw-4rem))] overflow-hidden rounded-sheet bg-surface p-0 text-body text-ink max-md:w-[min(560px,calc(100vw-24px))] max-sm:h-auto max-sm:max-h-[92dvh] max-sm:w-screen max-sm:pb-safe-2"
  >
    <Dialog.Title class="sr-only">Settings</Dialog.Title>
    <nav
      aria-label="Settings categories"
      class={[
        "navigation-rail navigation-divider w-full min-w-0 shrink-0 overflow-y-auto overscroll-contain pb-4 md:w-52 md:border-r",
        page && "max-md:hidden",
      ]}
    >
      <div
        class="navigation-crown sticky top-0 z-10 flex min-h-14 items-center justify-between border-b bg-inherit px-5 max-md:pr-3"
      >
        <span aria-hidden="true" class="text-base font-semibold tracking-tight">Settings</span>
        {#if !desktop.current}<Button
            icon="close"
            variant="quiet"
            label="Close dialog"
            onclick={onclose}
          />{/if}
      </div>
      <div class="grid gap-0.5 px-3 pt-4">
        {#each sections as section, index (section.name)}
          {#if section.group}
            <div
              aria-hidden="true"
              class="mb-1 px-2.5 text-tiny font-medium tracking-wider text-muted uppercase"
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
            class="navigation-row group flex min-h-8 w-full items-center gap-2.5 rounded-control px-2.5 text-left text-ink transition-colors aria-[current=page]:font-semibold max-md:min-h-11 pointer-coarse:min-h-11"
            onclick={() => navigate(section.name)}
          >
            <span
              class="grid size-5 shrink-0 place-items-center text-muted group-aria-[current=page]:text-ink"
            >
              <Icon name={section.icon} size={16} />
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
          class="flex min-h-14 shrink-0 items-center gap-2 border-b border-rule px-5 max-md:px-2"
        >
          {#if !desktop.current}<Button
              data-back
              variant="quiet"
              icon="left"
              label="Back to settings"
              onclick={() => navigate()}
            />{/if}
          <h2 class="flex-1 text-base font-semibold tracking-tight" aria-live="polite">{page}</h2>
          <Button icon="close" variant="quiet" label="Close dialog" onclick={onclose} />
        </header>
        {#key page}
          <div class="min-h-0 flex-1 overflow-y-auto overscroll-contain max-sm:flex-auto">
            <div
              class="mx-auto grid max-w-[46.5rem] gap-6 px-7 py-7 max-sm:gap-5 max-sm:px-4 max-sm:py-5"
            >
              {#if page === "Machines"}
                <MachineSettings focus={recovery} {onclose} />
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
