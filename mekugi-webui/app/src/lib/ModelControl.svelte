<script lang="ts" module>
  import type { Model } from "./protocol";

  export type ModelProviderKind = "mekugi" | "agy" | "gemini" | "acp";

  export interface ModelProviderGroup {
    id: string;
    label: string;
    kind: ModelProviderKind;
    models: Model[];
    ready?: boolean;
    error?: string;
  }
</script>

<script lang="ts">
  import Keycaps from "./ui/Keycaps.svelte";
  import Check from "@lucide/svelte/icons/check";
  import Search from "@lucide/svelte/icons/search";
  import Star from "@lucide/svelte/icons/star";
  import { untrack, type Snippet } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import AgyMark from "./AgyMark.svelte";
  import Mark from "./Mark.svelte";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import * as Dialog from "./ui/dialog";
  import RadioChoices from "./ui/RadioChoices.svelte";
  import { formatEffortLabel } from "./persistent";
  import Icon from "./ui/Icon.svelte";
  import * as Popover from "./ui/popover";

  const FAVORITES_KEY = "mekugi:model-favorites";

  function loadFavorites(): string[] {
    if (typeof localStorage === "undefined") return [];
    try {
      const raw = localStorage.getItem(FAVORITES_KEY);
      const parsed = raw ? JSON.parse(raw) : [];
      return Array.isArray(parsed) ? parsed.filter((v): v is string => typeof v === "string") : [];
    } catch {
      return [];
    }
  }

  function saveFavorites(ids: string[]) {
    if (typeof localStorage === "undefined") return;
    try {
      localStorage.setItem(FAVORITES_KEY, JSON.stringify(ids));
    } catch {
      // Ignore storage quota / privacy mode failures.
    }
  }

  let {
    open = $bindable(false),
    models,
    model,
    pendingLabel,
    effort,
    automatic = false,
    fast,
    profile,
    compact = false,
    showEffort = true,
    disabled = false,
    providers,
    activeProvider,
    providerKind = "mekugi",
    onprovider,
    onopen,
    onmodel,
    oneffort,
    onfast,
    extra,
  }: {
    open?: boolean;
    models: Model[];
    model: string;
    pendingLabel?: string;
    effort: string;
    automatic?: boolean;
    fast?: boolean;
    profile?: string;
    compact?: boolean;
    showEffort?: boolean;
    disabled?: boolean;
    providers?: ModelProviderGroup[];
    activeProvider?: string;
    providerKind?: ModelProviderKind;
    onprovider?: (providerId: string) => void;
    onopen?: () => void;
    onmodel: (model: string, providerId?: string) => void;
    oneffort: (effort: string) => void;
    onfast?: () => void;
    extra?: Snippet;
  } = $props();

  let search = $state("");
  let railTab = $state<string | undefined>(undefined);
  let favorites = $state<string[]>(loadFavorites());

  const groups = $derived<ModelProviderGroup[]>(
    providers && providers.length > 0
      ? providers
      : [
          {
            id: activeProvider ?? providerKind,
            label:
              providerKind === "agy"
                ? "Antigravity"
                : providerKind === "gemini"
                  ? "Gemini"
                  : providerKind === "acp"
                    ? "ACP"
                    : "Mekugi",
            kind: providerKind,
            models,
          },
        ],
  );

  const selectedProviderId = $derived(activeProvider ?? groups[0]?.id ?? "mekugi");
  const hasFavorites = $derived(
    groups.some((group) =>
      group.models.some((item) => favorites.includes(group.id + ":" + (item.id || item.model))),
    ),
  );
  const defaultRail = $derived(hasFavorites ? "favorites" : selectedProviderId);
  const activeRail = $derived(
    railTab === "favorites"
      ? "favorites"
      : railTab && groups.some((g) => g.id === railTab)
        ? railTab
        : defaultRail,
  );

  $effect(() => {
    if (open) {
      favorites = loadFavorites();
      untrack(() => onopen?.());
    } else {
      search = "";
      railTab = undefined;
    }
  });

  const activeGroup = $derived(groups.find((g) => g.id === selectedProviderId) ?? groups[0]);
  const activeRailGroup = $derived(
    activeRail === "favorites" ? undefined : groups.find((g) => g.id === activeRail),
  );
  const activeRailError = $derived.by(() => {
    if (!activeRailGroup) return undefined;
    const raw = activeRailGroup.error?.trim();
    if (raw) return raw.replace(/^authenticate:\s*/i, "");
    if (activeRailGroup.ready === false) {
      return activeRailGroup.kind === "gemini"
        ? "Gemini session expired or not signed in."
        : `${activeRailGroup.label} is not ready.`;
    }
    return undefined;
  });
  const currentKind = $derived<ModelProviderKind>(activeGroup?.kind ?? providerKind);

  const current = $derived(
    (activeGroup?.models ?? models).find((item) => item.id === model || item.model === model) ??
      models.find((item) => item.id === model || item.model === model),
  );
  const name = $derived(pendingLabel || current?.displayName || model || "Model");
  const levels = $derived(
    currentKind === "gemini"
      ? []
      : (current?.supportedReasoningEfforts?.map((item) => item.reasoningEffort) ?? []),
  );
  const defaultEffort = $derived(current?.defaultReasoningEffort);
  const implicitDefault = $derived(
    automatic && (!defaultEffort || !levels.includes(defaultEffort)),
  );
  const activeEffort = $derived(effort || (implicitDefault ? "Default" : defaultEffort) || "");
  const mobile = new MediaQuery("(max-width: 39.999rem)");
  const speedLabel = $derived(onfast ? (fast ? ", Fast on" : ", Fast off") : "");
  const activeFast = $derived(!!onfast && fast);
  const efforts = $derived(implicitDefault ? ["Default", ...levels] : levels);

  interface ModelRow {
    providerId: string;
    kind: ModelProviderKind;
    id: string;
    label: string;
    favKey: string;
  }

  const railRows = $derived.by<ModelRow[]>(() => {
    const query = search.trim().toLowerCase();
    const list: ModelRow[] = [];
    const sourceGroups =
      activeRail === "favorites" ? groups : groups.filter((g) => g.id === activeRail);

    for (const group of sourceGroups) {
      for (const item of group.models) {
        const id = item.id || item.model;
        const label = item.displayName || item.model || item.id;
        const favKey = group.id + ":" + id;
        if (activeRail === "favorites" && !favorites.includes(favKey)) continue;
        if (
          query &&
          !label.toLowerCase().includes(query) &&
          !id.toLowerCase().includes(query) &&
          !group.label.toLowerCase().includes(query)
        ) {
          continue;
        }
        list.push({ providerId: group.id, kind: group.kind, id, label, favKey });
      }
    }
    return list;
  });

  function toggleFavorite(favKey: string, event: MouseEvent) {
    event.stopPropagation();
    if (railTab === undefined && activeRail !== "favorites") {
      railTab = activeRail;
    }
    const next = favorites.includes(favKey)
      ? favorites.filter((k) => k !== favKey)
      : [...favorites, favKey];
    favorites = next;
    saveFavorites(next);
  }

  function pickRow(row: ModelRow) {
    if (disabled) return;
    if (row.providerId !== selectedProviderId) {
      onprovider?.(row.providerId);
    }
    onmodel(row.id, row.providerId);
  }

  function selectRail(id: string) {
    railTab = id;
    if (id !== "favorites" && id !== selectedProviderId && onprovider) {
      onprovider(id);
    }
  }

  const trigger = $derived({
    title: "Model settings",
    disabled: !!pendingLabel,
    "aria-busy": pendingLabel ? true : undefined,
    "aria-label":
      "Model settings: " +
      name +
      (levels.length && activeEffort ? ", " + activeEffort : "") +
      speedLabel +
      (profile ? ", " + profile : ""),
    class:
      "inline-flex min-h-8 min-w-0 max-w-full items-center justify-center gap-1.5 rounded-control px-2.5 text-body font-medium text-(--mk-ink) hover:bg-ui-muted aria-expanded:bg-ui-accent max-sm:min-h-11 max-sm:min-w-11 max-sm:gap-1 max-sm:px-1 pointer-coarse:min-h-11",
  });
</script>

{#snippet providerIcon(kind: ModelProviderKind, size = 15)}
  {#if kind === "agy" || kind === "gemini" || kind === "acp"}
    <AgyMark {size} {kind} />
  {:else}
    <Mark {size} />
  {/if}
{/snippet}

{#snippet currentSettings()}
  {#if compact}
    <span class:text-warning-ink={activeFast}><Icon name={activeFast ? "flash" : "sliders"} /></span
    >
  {:else}
    <span class="shrink-0 text-muted">{@render providerIcon(currentKind, 14)}</span>
    <span class="min-w-0 max-w-56 truncate">{name}</span>
    {#if showEffort && levels.length && activeEffort}
      <span class="shrink-0 font-normal text-muted capitalize"
        >{formatEffortLabel(activeEffort)}</span
      >
    {/if}
    {#if activeFast}
      <span class="shrink-0 text-warning-ink"><Icon name="flash" size={14} /></span>
    {/if}
    {#if profile && showEffort}
      <span class="min-w-0 max-w-48 truncate text-small text-muted" title={profile}>{profile}</span>
    {/if}
    <span class="shrink-0 text-muted"><Icon name="chevron" /></span>
  {/if}
{/snippet}

{#snippet choices()}
  <div class="flex min-h-[16.5rem] flex-col sm:flex-row">
    <div
      role="tablist"
      aria-label="Model providers"
      class="flex shrink-0 flex-row items-center gap-1 border-b border-(--mk-edge) px-2 py-1.5 sm:w-12 sm:flex-col sm:border-r sm:border-b-0 sm:px-0 sm:py-2"
    >
      <button
        type="button"
        role="tab"
        aria-selected={activeRail === "favorites"}
        aria-label="Favorite models"
        title="Favorites"
        class={[
          "relative flex size-9 items-center justify-center rounded-control transition-colors max-sm:size-11",
          activeRail === "favorites"
            ? "bg-ui-muted text-ink"
            : "text-muted hover:bg-ui-muted/60 hover:text-ink",
        ]}
        onclick={() => selectRail("favorites")}
      >
        <Star
          class="size-4"
          fill={activeRail === "favorites" ? "currentColor" : "none"}
          aria-hidden="true"
        />
        {#if activeRail === "favorites"}
          <span
            class="hidden sm:block absolute top-1.5 right-[-5px] bottom-1.5 w-0.5 rounded-full bg-accent"
            aria-hidden="true"
          ></span>
        {/if}
      </button>
      <div class="hidden h-px w-6 bg-(--mk-edge) sm:my-0.5 sm:block" aria-hidden="true"></div>
      {#each groups as group (group.id)}
        {@const active = activeRail === group.id}
        {@const hasError = group.ready === false || !!group.error}
        <button
          type="button"
          role="tab"
          aria-selected={active}
          aria-label={group.label}
          title={hasError ? `${group.label} (needs attention)` : group.label}
          class={[
            "relative flex size-9 items-center justify-center rounded-control transition-colors max-sm:size-11",
            active ? "bg-ui-muted text-ink" : "text-muted hover:bg-ui-muted/60 hover:text-ink",
          ]}
          onclick={() => selectRail(group.id)}
        >
          {@render providerIcon(group.kind, 17)}
          {#if hasError}
            <span
              class="absolute top-1.5 right-1.5 size-1.5 rounded-full bg-error"
              aria-hidden="true"
            ></span>
          {/if}
          {#if active}
            <span
              class="hidden sm:block absolute top-1.5 right-[-5px] bottom-1.5 w-0.5 rounded-full bg-accent"
              aria-hidden="true"
            ></span>
          {/if}
        </button>
      {/each}
    </div>

    <div class="flex min-w-0 flex-1 flex-col">
      <div class="border-b border-(--mk-edge) px-3 py-2">
        <div class="flex items-center gap-2 text-muted">
          <Search class="size-3.5 shrink-0" aria-hidden="true" />
          <input
            type="text"
            bind:value={search}
            placeholder="Search models…"
            aria-label="Search models"
            class="w-full min-w-0 bg-transparent text-body text-ink outline-none placeholder:text-muted"
          />
        </div>
      </div>

      <div
        role="radiogroup"
        aria-label="Model"
        class="flex-1 overflow-y-auto overscroll-contain p-1.5 sm:max-h-60"
      >
        {#if railRows.length === 0}
          {#if activeRailError}
            <div class="p-2">
              <Alert>
                {activeRailError}{#if activeRailGroup?.kind === "gemini" && !/extension|cookie/i.test(activeRailError)}{" "}Sync
                  fresh Google cookies via the browser extension.{/if}
              </Alert>
            </div>
          {:else}
            <p class="px-2.5 py-4 text-small text-muted">
              {activeRail === "favorites" ? "Star models to pin them here." : "No matching models."}
            </p>
          {/if}
        {:else}
          {#each railRows as row, idx (row.favKey)}
            {@const isSelected =
              row.providerId === selectedProviderId &&
              (row.id === current?.id || row.id === current?.model || row.id === model)}
            {@const isFav = favorites.includes(row.favKey)}
            <div
              class={[
                "group flex w-full items-center gap-1 rounded-control transition-colors",
                isSelected
                  ? "bg-ui-muted/80 font-medium text-ink"
                  : "text-ink/90 hover:bg-ui-muted/60",
                disabled && "pointer-events-none opacity-50",
              ]}
            >
              <button
                type="button"
                role="radio"
                aria-checked={isSelected}
                {disabled}
                class="flex min-w-0 flex-1 items-center gap-2 rounded-control px-2.5 py-1.5 text-left text-body max-sm:min-h-11"
                onclick={() => pickRow(row)}
              >
                <span class="shrink-0 text-muted" aria-hidden="true"
                  >{@render providerIcon(row.kind, 15)}</span
                >
                <span class="min-w-0 flex-1 truncate" title={row.label}>{row.label}</span>
                {#if isSelected}
                  <Check class="size-3.5 shrink-0 text-ink" aria-hidden="true" />
                {/if}
              </button>
              <button
                type="button"
                aria-label={isFav ? "Remove " + row.label + " from favorites" : "Star " + row.label}
                title={isFav ? "Unstar" : "Star"}
                class={[
                  "flex size-6 shrink-0 items-center justify-center rounded text-muted transition-opacity hover:text-ink max-sm:size-11",
                  isFav
                    ? "opacity-100 text-warning-ink"
                    : "opacity-0 group-hover:opacity-100 focus:opacity-100 max-sm:opacity-100",
                ]}
                onclick={(e) => toggleFavorite(row.favKey, e)}
              >
                <Star class="size-3" fill={isFav ? "currentColor" : "none"} aria-hidden="true" />
              </button>
              {#if idx < 9 && !mobile.current}
                <span class="mr-2 hidden sm:inline-flex"
                  ><Keycaps binding={"Mod+" + (idx + 1)} /></span
                >
              {/if}
            </div>
          {/each}
        {/if}
      </div>
    </div>

    {#if levels.length}
      <div
        class="flex shrink-0 flex-col border-t border-(--mk-edge) sm:w-44 sm:border-t-0 sm:border-l"
      >
        <div
          class="flex items-center justify-between gap-2 border-b border-(--mk-edge) px-3 py-2 text-small text-muted"
        >
          <span class="font-medium">Reasoning</span>
          <span class="min-w-0 truncate text-right" title={name}>{name}</span>
        </div>
        <div role="radiogroup" aria-label="Reasoning effort" class="flex flex-col gap-0.5 p-1.5">
          {#each efforts as level (level)}
            {@const isSelected = activeEffort === level}
            <button
              type="button"
              role="radio"
              aria-checked={isSelected}
              {disabled}
              class={[
                "flex w-full items-center justify-between gap-2 rounded-control px-2.5 py-1.5 text-left text-body transition-colors max-sm:min-h-11",
                isSelected
                  ? "bg-ui-muted/80 font-medium text-ink"
                  : "text-ink/90 hover:bg-ui-muted/60",
              ]}
              onclick={() =>
                oneffort(
                  automatic && (level === defaultEffort || level === "Default") ? "" : level,
                )}
            >
              <span class="capitalize">{formatEffortLabel(level)}</span>
              {#if isSelected}
                <Check class="size-3.5 shrink-0 text-ink" aria-hidden="true" />
              {/if}
            </button>
          {/each}
        </div>
      </div>
    {/if}
  </div>

  {#if onfast || extra}
    <div
      class="flex flex-wrap items-center justify-between gap-2 border-t border-(--mk-edge) px-3 py-2 text-body"
    >
      <div class="shrink-0 whitespace-nowrap">
        {#if onfast}
          <RadioChoices
            label="Speed"
            options={["Standard", "Fast"]}
            value={fast ? "Fast" : "Standard"}
            {disabled}
            onchange={() => onfast?.()}
          >
            {#snippet children(speed)}
              <span class="inline-flex items-center gap-1 whitespace-nowrap">
                {#if speed === "Fast"}<Icon name="flash" size={14} />{/if}
                {speed}
              </span>
            {/snippet}
          </RadioChoices>
        {/if}
      </div>
      {#if extra}
        <div class="flex items-center gap-1.5">
          {@render extra()}
        </div>
      {/if}
    </div>
  {/if}
{/snippet}

{#if mobile.current}
  <Dialog.Root bind:open>
    <Dialog.Trigger {...trigger}>{@render currentSettings()}</Dialog.Trigger>
    <Dialog.Content
      showCloseButton={false}
      aria-describedby={undefined}
      class="flex max-h-[83dvh] flex-col overflow-hidden rounded-t-2xl p-0 text-body max-sm:max-h-[83dvh] max-sm:pb-[max(0.5rem,env(safe-area-inset-bottom))]"
    >
      <header class="flex min-h-14 shrink-0 items-center justify-between px-3">
        <Dialog.Title class="text-[1.08rem] font-[550]">Model settings</Dialog.Title>
        <Dialog.Close>
          {#snippet child({ props })}<Button
              {...props}
              icon="close"
              label="Close model settings"
              variant="quiet"
            />{/snippet}
        </Dialog.Close>
      </header>
      <div class="min-h-0 overflow-y-auto overscroll-contain">{@render choices()}</div>
    </Dialog.Content>
  </Dialog.Root>
{:else}
  <Popover.Root bind:open>
    <Popover.Trigger {...trigger}>{@render currentSettings()}</Popover.Trigger>
    <Popover.Content
      side="top"
      align="end"
      sideOffset={8}
      collisionPadding={12}
      aria-label="Model settings"
      class="max-h-(--bits-popover-content-available-height) w-[min(34rem,calc(100vw-24px))] gap-0 overflow-hidden rounded-[0.9375rem] p-0"
    >
      {@render choices()}
    </Popover.Content>
  </Popover.Root>
{/if}
