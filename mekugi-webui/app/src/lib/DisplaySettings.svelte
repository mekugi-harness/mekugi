<script lang="ts">
  import { appearance, themes } from "./theme.svelte";
  import {
    preferences,
    presets,
    palettes,
    hookModes,
    thoughtModes,
    toolModes,
    timestampModes,
    telemetryModes,
    type HookMode,
    type ThoughtMode,
    type ToolMode,
    type TimestampMode,
    type TelemetryMode,
  } from "./preferences.svelte";
  import Icon from "./ui/Icon.svelte";
  import Picker from "./ui/Picker.svelte";
  import RadioChoices, { segments, segment } from "./ui/RadioChoices.svelte";
  import Switch from "./ui/Switch.svelte";
  import * as ToggleGroup from "./ui/toggle-group";

  let { appearancePage = false, compact = false }: { appearancePage?: boolean; compact?: boolean } =
    $props();
  const themeIcons = { system: "monitor", light: "sun", dark: "moon" } as const;
  const swatches = {
    sumi: "bg-swatch-sumi",
    violet: "bg-swatch-violet",
    mono: "bg-swatch-mono",
  };
  const heading = "mb-1 text-[0.9375rem] leading-[1.5] font-[530] text-ink";
  const row =
    "flex min-h-12 flex-wrap items-center justify-between gap-x-3 border-t border-rule px-1 py-1.5 text-(--mk-ink) max-md:min-h-11 max-md:py-0";
  const picker =
    "w-[7.4rem] max-w-full rounded-control border-(--mk-edge) bg-(--mk-well) text-[0.83rem] font-normal max-md:min-h-11 pointer-coarse:min-h-11";
  const label = (name: string) => name[0].toUpperCase() + name.slice(1);
  const choices = (values: readonly string[], labels: Record<string, string> = {}) => [
    { choices: values.map((value) => ({ value, label: labels[value] ?? label(value) })) },
  ];
</script>

{#snippet toolActivity()}
  <div class={compact ? "mt-2 flex min-h-10 items-center justify-between gap-3" : row}>
    Tool activity
    <Picker
      label="Tool activity"
      class={picker}
      value={preferences.tools}
      groups={choices(toolModes)}
      onchange={(value) => preferences.setTools(value as ToolMode)}
    />
  </div>
{/snippet}

{#snippet preset()}
  {#if preferences.preset === "custom"}<span class="text-muted">Custom view</span>{/if}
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
    class={segments}
    aria-label="View preset"
  >
    {#each presets as name (name)}
      <ToggleGroup.Item value={name} class={segment}>{label(name)}</ToggleGroup.Item>
    {/each}
  </ToggleGroup.Root>
{/snippet}

{#snippet eventLabels()}
  <div class={compact ? "flex min-h-10 items-center justify-between" : row}>
    Event labels
    <Switch
      label="Event labels"
      checked={preferences.eventLabels}
      onchange={(value) => preferences.setEventLabels(value)}
    />
  </div>
{/snippet}

{#snippet liveDiff()}
  <Switch
    label="Live Diff"
    checked={preferences.liveDiff}
    onchange={(value) => preferences.setLiveDiff(value)}
  />
{/snippet}

{#if appearancePage}
  <section>
    <h3 class={heading}>Theme</h3>
    <RadioChoices
      label="Theme"
      options={themes}
      value={appearance.choice}
      onchange={(theme) => appearance.set(theme)}
    >
      {#snippet children(theme)}
        <Icon name={themeIcons[theme]} size={15} />{label(theme)}
      {/snippet}
    </RadioChoices>
  </section>
  <section>
    <h3 class={heading}>Palette</h3>
    <RadioChoices
      label="Chroma palette"
      options={palettes}
      value={preferences.palette}
      onchange={(palette) => preferences.setPalette(palette)}
    >
      {#snippet children(palette)}
        <span
          aria-hidden="true"
          class={["h-3.5 w-4.5 rounded-sm border border-(--mk-edge)", swatches[palette]]}
        ></span>
        {label(palette)}
      {/snippet}
    </RadioChoices>
  </section>
{:else if compact}
  {@render preset()}
  {@render toolActivity()}
  {@render eventLabels()}
  <div class="flex items-center justify-between">
    Live Diff {@render liveDiff()}
  </div>
{:else}
  <section>
    <h3 class={heading}>View preset</h3>
    {@render preset()}
  </section>
  <section>
    <h3 class={heading}>Transcript</h3>
    <div class={row}>
      Hooks
      <Picker
        label="Hooks visibility"
        class={picker}
        value={preferences.hooks}
        groups={choices(hookModes)}
        onchange={(value) => preferences.setHooks(value as HookMode)}
      />
    </div>
    <div class={row}>
      Thoughts
      <Picker
        label="Thoughts"
        class={picker}
        value={preferences.thoughts}
        groups={choices(thoughtModes, { expanded: "Open" })}
        onchange={(value) => preferences.setThoughts(value as ThoughtMode)}
      />
    </div>
    {@render toolActivity()}
    {@render eventLabels()}
    <div class={row}>
      Timestamps
      <Picker
        label="Inline timestamps"
        class={picker}
        value={preferences.timestamps}
        groups={choices(timestampModes, { auto: "Always", hover: "On hover" })}
        onchange={(value) => preferences.setTimestamps(value as TimestampMode)}
      />
    </div>
  </section>
  <section>
    <h3 class={heading}>Agents and changes</h3>
    <div class={row}>
      Agent details
      <Picker
        label="Agent telemetry"
        class={picker}
        value={preferences.telemetry}
        groups={choices(telemetryModes, { detailed: "Full" })}
        onchange={(value) => preferences.setTelemetry(value as TelemetryMode)}
      />
    </div>
    <div class="{row} min-h-14 max-md:min-h-14">
      <div>
        Live Diff
        <p class="text-[0.79rem] text-muted">Saved Diff stays available.</p>
      </div>
      {@render liveDiff()}
    </div>
  </section>
{/if}
