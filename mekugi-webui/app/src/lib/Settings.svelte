<script lang="ts" module>
  import { createContext } from "svelte";
  import type { Machine } from "./hub.svelte";

  const sections = [
    { name: "Appearance", icon: "sun" },
    { name: "Conversation", icon: "sliders" },
    { name: "Machines", icon: "server" },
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
    class="flex h-[min(656px,86dvh)] w-[min(1000px,calc(100vw-64px))] overflow-hidden rounded-sheet bg-surface p-0 text-body text-ink max-md:w-[min(560px,calc(100vw-24px))] max-sm:h-auto max-sm:max-h-[92dvh] max-sm:w-screen max-sm:pb-safe-2"
  >
    <Dialog.Title class="sr-only">Settings</Dialog.Title>
    <nav
      aria-label="Settings categories"
      class={[
        "w-full min-w-0 shrink-0 overflow-y-auto bg-ground p-3 md:w-[208px] md:border-r md:border-rule",
        page && "max-md:hidden",
      ]}
    >
      <div
        class="mb-3 flex h-8 items-center justify-between px-2.5 max-md:h-11 text-base font-semibold"
      >
        Settings
        {#if !desktop.current}<Button
            icon="close"
            variant="quiet"
            label="Close dialog"
            onclick={onclose}
          />{/if}
      </div>
      {#each sections as section (section.name)}
        {@const active = page === section.name}
        <button
          type="button"
          data-page={section.name}
          aria-current={active ? "page" : undefined}
          class={[
            "flex min-h-9 w-full items-center gap-2.5 rounded-control px-2.5 text-left text-muted hover:bg-active/60 hover:text-ink aria-[current=page]:bg-active aria-[current=page]:font-medium aria-[current=page]:text-ink max-md:min-h-12 pointer-coarse:min-h-11",
            section.name === "Machines" ? "mt-3" : "mt-1",
          ]}
          onclick={() => navigate(section.name)}
        >
          <Icon name={section.icon} />{section.name}
          <span class="ml-auto -rotate-90 md:hidden"><Icon name="chevron" /></span>
        </button>
      {/each}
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
          <h2 class="flex-1 text-base font-semibold" aria-live="polite">{page}</h2>
          <Button icon="close" variant="quiet" label="Close dialog" onclick={onclose} />
        </header>
        {#key page}
          <div class="min-h-0 flex-1 overflow-y-auto overscroll-contain max-sm:flex-auto">
            <div
              class="mx-auto grid max-w-[744px] gap-6 px-7 py-7 max-sm:gap-5 max-sm:px-4 max-sm:py-5"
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
