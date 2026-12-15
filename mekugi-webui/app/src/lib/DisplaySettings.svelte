<script lang="ts" module>
  export const displaySegment =
    "h-8 min-w-0 flex-1 rounded-[5px] border-0 bg-transparent px-2 text-body font-medium text-muted shadow-none hover:bg-transparent hover:text-ink data-[state=on]:bg-surface data-[state=on]:text-ink data-[state=on]:shadow-xs max-sm:h-11 pointer-coarse:h-11";
</script>

<script lang="ts">
  import { appearance, themes } from "./theme.svelte";
  import {
    preferences,
    presets,
    hookModes,
    thoughtModes,
    timestampModes,
    telemetryModes,
    type HookMode,
    type ThoughtMode,
    type TimestampMode,
    type TelemetryMode,
  } from "./preferences.svelte";
  import Icon from "./ui/Icon.svelte";
  import Picker from "./ui/Picker.svelte";
  import * as ToggleGroup from "./ui/toggle-group";

  let { appearancePage = false, compact = false }: { appearancePage?: boolean; compact?: boolean } =
    $props();

  const themeIcons = { system: "monitor", light: "sun", dark: "moon" } as const;
  const palettes = [
    { id: "sumi", swatch: "bg-swatch-sumi", dot: "bg-live" },
    { id: "violet", swatch: "bg-swatch-violet", dot: "bg-accent" },
    { id: "mono", swatch: "bg-swatch-mono", dot: "bg-on-primary/70" },
  ] as const;
  const heading = "mb-2 text-small font-semibold tracking-tight";
  const group = "divide-y divide-border/70 rounded-card bg-ground px-4 dark:bg-raised/50";
  const row = "flex min-h-13 items-center justify-between gap-3 py-2";
  const picker = "w-40 shrink-0 max-sm:w-32 rounded-control bg-surface ring-1 ring-border";
  const tile =
    "relative flex min-h-16 min-w-0 flex-col items-center justify-center gap-1.5 rounded-card bg-ground px-1 py-3 font-medium transition-colors hover:bg-raised aria-pressed:bg-active aria-pressed:ring-1 aria-pressed:ring-accent dark:bg-raised/35 dark:hover:bg-raised dark:aria-pressed:bg-active";
  const label = (name: string) => name[0].toUpperCase() + name.slice(1);
  const choices = (values: readonly string[], labels: Record<string, string> = {}) => [
    { choices: values.map((value) => ({ value, label: labels[value] ?? label(value) })) },
  ];
</script>

{#snippet preset()}
  <ToggleGroup.Root
    type="single"
    bind:value={
      () => (preferences.preset === "custom" ? "" : preferences.preset),
      (value) => {
        const preset = presets.find((name) => name === value);
        if (preset) preferences.applyPreset(preset);
      }
    }
    spacing={1}
    class="grid w-full grid-cols-3 gap-0.5 rounded-control bg-active/80 p-0.5 sm:max-w-[276px]"
    aria-label="View preset"
  >
    {#each presets as name (name)}
      <ToggleGroup.Item value={name} class={displaySegment}>{label(name)}</ToggleGroup.Item>
    {/each}
  </ToggleGroup.Root>
{/snippet}

{#snippet liveDiff()}
  <button
    class="group flex min-h-11 min-w-11 shrink-0 items-center justify-end rounded-control"
    type="button"
    role="switch"
    aria-label="Live Diff"
    aria-checked={preferences.liveDiff}
    onclick={() => preferences.setLiveDiff(!preferences.liveDiff)}
  >
    <span
      class="flex h-5 w-9 items-center rounded-full bg-muted p-0.5 transition-colors group-aria-checked:bg-primary"
    >
      <span
        class="size-4 rounded-full bg-surface transition-transform group-aria-checked:translate-x-4 group-aria-checked:bg-on-primary"
      ></span>
    </span>
  </button>
{/snippet}

{#if appearancePage}
  <section>
    <h3 class={heading}>Theme</h3>
    <div role="group" aria-label="Theme" class="grid grid-cols-3 gap-3 max-sm:gap-2">
      {#each themes as theme (theme)}
        <button
          type="button"
          class={tile}
          aria-pressed={appearance.choice === theme}
          onclick={() => appearance.set(theme)}
        >
          {#if appearance.choice === theme}<span class="absolute right-2 top-2 text-accent-ink"
              ><Icon name="check" size={14} /></span
            >{/if}
          <Icon name={themeIcons[theme]} size={20} />{label(theme)}
        </button>
      {/each}
    </div>
  </section>
  <section>
    <h3 class={heading}>Palette</h3>
    <div role="group" aria-label="Chroma palette" class="grid grid-cols-3 gap-3 max-sm:gap-2">
      {#each palettes as palette (palette.id)}
        <button
          type="button"
          class={tile}
          aria-pressed={preferences.palette === palette.id}
          onclick={() => preferences.setPalette(palette.id)}
        >
          {#if preferences.palette === palette.id}<span
              class="absolute right-2 top-2 text-accent-ink"><Icon name="check" size={14} /></span
            >{/if}
          <span
            aria-hidden="true"
            class={["flex h-6 items-center gap-1 rounded-full px-2", palette.swatch]}
          >
            <span class={["size-2 rounded-full", palette.dot]}></span>
            <span class="size-2 rounded-full bg-working"></span>
          </span>
          {label(palette.id)}
        </button>
      {/each}
    </div>
  </section>
{:else if compact}
  {#if preferences.preset === "custom"}<span class="text-muted">Custom view</span>{/if}
  {@render preset()}
  <div class="flex items-center justify-between">
    Live Diff {@render liveDiff()}
  </div>
{:else}
  <section>
    <h3 class={heading}>View preset</h3>
    <div class={group}>
      <div class="{row} max-sm:flex-col max-sm:items-start">
        <div>
          <div class="font-medium">{label(preferences.preset)}</div>
          <p class="mt-1 text-muted">Sets transcript and agent details in this browser.</p>
        </div>
        {@render preset()}
      </div>
    </div>
  </section>
  <section>
    <h3 class={heading}>Transcript</h3>
    <div class={group}>
      <div class={row}>
        <span class="font-medium">Hooks</span>
        <div class={picker}>
          <Picker
            label="Hooks visibility"
            class="w-full pointer-coarse:min-h-11"
            value={preferences.hooks}
            groups={choices(hookModes)}
            onchange={(value) => preferences.setHooks(value as HookMode)}
          />
        </div>
      </div>
      <div class={row}>
        <span class="font-medium">Thoughts</span>
        <div class={picker}>
          <Picker
            label="Thoughts"
            class="w-full pointer-coarse:min-h-11"
            value={preferences.thoughts}
            groups={choices(thoughtModes, { expanded: "Open" })}
            onchange={(value) => preferences.setThoughts(value as ThoughtMode)}
          />
        </div>
      </div>
      <div class={row}>
        <span class="font-medium">Timestamps</span>
        <div class={picker}>
          <Picker
            label="Inline timestamps"
            class="w-full pointer-coarse:min-h-11"
            value={preferences.timestamps}
            groups={choices(timestampModes, { auto: "Always" })}
            onchange={(value) => preferences.setTimestamps(value as TimestampMode)}
          />
        </div>
      </div>
    </div>
  </section>
  <section>
    <h3 class={heading}>Agents and changes</h3>
    <div class={group}>
      <div class={row}>
        <span class="font-medium">Agent details</span>
        <div class={picker}>
          <Picker
            label="Agent telemetry"
            class="w-full pointer-coarse:min-h-11"
            value={preferences.telemetry}
            groups={choices(telemetryModes, { detailed: "Full" })}
            onchange={(value) => preferences.setTelemetry(value as TelemetryMode)}
          />
        </div>
      </div>
      <div class={row}>
        <div>
          <span class="font-medium">Live Diff</span>
          <p class="mt-1 text-muted">Saved Diff stays available.</p>
        </div>
        {@render liveDiff()}
      </div>
    </div>
  </section>
{/if}
