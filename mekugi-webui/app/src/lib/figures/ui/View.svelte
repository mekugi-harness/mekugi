<script lang="ts">
  import { getContext } from "svelte";
  import { SvelteMap } from "svelte/reactivity";
  import CardLinks from "../cards/Links.svelte";
  import SharedSources from "../shared/View.svelte";
  import Code from "../../Code.svelte";
  import DiffView from "../../DiffView.svelte";
  import FigureView from "../../FigureView.svelte";
  import ImageViewer from "../../ImageViewer.svelte";
  import Markdown from "../../Markdown.svelte";
  import MarkdownImage from "../../MarkdownImage.svelte";
  import { markdownImages, type MarkdownImages } from "../../markdown";
  import MathView from "../../Math.svelte";
  import ResponseCopy from "../../ResponseCopy.svelte";
  import type { FigureCell } from "../../figure";
  import { pathLanguage } from "../../highlight";
  import Button from "../../ui/Button.svelte";
  import Field from "../../ui/Field.svelte";
  import { Input } from "../../ui/input";
  import Picker from "../../ui/Picker.svelte";
  import RadioChoices from "../../ui/RadioChoices.svelte";
  import { Separator } from "../../ui/separator";
  import { Skeleton } from "../../ui/skeleton";
  import { caret } from "../../ui/styles";
  import Switch from "../../ui/Switch.svelte";
  import Tag from "../../ui/Tag.svelte";
  import { uiHostActions, type UiHostAction, type UiHostActionHandler } from "./actions";
  import { amount, type Model, type Frame } from "./model";

  let { model, preview }: { model: Model; preview: boolean } = $props();
  const edits = new Map<string, FigureCell>();
  const checkedItems = new SvelteMap<string, boolean>();
  const imageStream = getContext<(() => MarkdownImages) | undefined>(markdownImages);
  const hostAction = getContext<UiHostActionHandler | undefined>(uiHostActions);
  let frame = $derived(model.resume(edits));
  let rejected = $state(false);

  function triggerAction(action: UiHostAction) {
    if (!preview) hostAction?.(action);
  }

  function isChecked(nodeKey: string | number, index: number, fallback: boolean): boolean {
    const k = `${nodeKey}:${index}`;
    return checkedItems.has(k) ? checkedItems.get(k)! : fallback;
  }

  function toggleChecked(nodeKey: string | number, index: number, fallback: boolean) {
    if (preview) return;
    const k = `${nodeKey}:${index}`;
    checkedItems.set(k, !isChecked(nodeKey, index, fallback));
  }

  function change(target: string, value: FigureCell) {
    const next = frame.change(target, value);
    rejected = !next;
    if (next) {
      edits.set(target, value);
      frame = next;
    }
    return !!next;
  }
</script>

{#snippet stack(nodes: Frame["nodes"])}
  <div class="grid min-w-0 grid-cols-1 gap-3.5">
    {@render contents(nodes)}
  </div>
{/snippet}

{#snippet contents(nodes: Frame["nodes"])}
  {#each nodes as item (item.key)}
    <div
      class={["min-w-0", item.kind === "Card" && "rounded-card bg-surface p-3"]}
      data-kind={item.kind}
    >
      {#if item.title && item.kind !== "Display" && item.kind !== "Code"}
        <h3 class="mb-1.5 text-base font-semibold">{item.title}</h3>
      {/if}
      {#if item.kind === "Stack" || item.kind === "Card"}
        {@render stack(item.children)}
      {:else if item.kind === "Row"}
        <div class="row flex flex-wrap items-center gap-3">{@render contents(item.children)}</div>
      {:else if item.kind === "Grid" || item.kind === "Cards"}
        <div class="columns grid gap-3" style:--columns={item.columns}>
          {@render contents(item.children)}
        </div>
      {:else if item.kind === "Pending"}
        <Skeleton
          role="progressbar"
          aria-label="Preparing content"
          class={[
            "motion-reduce:animate-none",
            item.component === "Slider"
              ? "h-9 w-full pointer-coarse:h-11"
              : item.component === "Metric" || item.component === "Math"
                ? "h-14 w-2/3"
                : [
                      "LineChart",
                      "BarChart",
                      "Table",
                      "Timeline",
                      "Diagram",
                      "Card",
                      "Cards",
                    ].includes(item.component)
                  ? "h-32 w-full"
                  : "h-6 w-2/3",
          ]}
        />
      {:else if item.kind === "Math"}
        <MathView tex={item.tex} display={item.display} />
      {:else if item.kind === "Divider"}
        <Separator />
      {:else if item.kind === "Heading"}
        <h3 class="text-lg font-semibold tracking-tight">{item.text}</h3>
      {:else if item.kind === "Value" || item.kind === "Text"}
        <p class="text-base whitespace-pre-line">{item.text}</p>
      {:else if item.kind === "Markdown"}
        <Markdown text={item.text} context={{ localOnly: true }} codeHeaders={!preview} />
      {:else if item.kind === "Code"}
        <div class="prose">
          <div class="code-header">
            {item.title || "Code"}
            {#if !preview}<ResponseCopy text={item.text} variant="code" />{/if}
          </div>
          <pre><code><Code code={item.text} lang={pathLanguage(item.title)} /></code></pre>
        </div>
      {:else if item.kind === "Diff"}
        <DiffView file={{ Diff: item.diff, Path: item.title }} workspace="" wrap />
      {:else if item.kind === "Badge"}
        <Tag><span class="whitespace-normal">{item.text}</span></Tag>
      {:else if item.kind === "Image"}
        {#if item.local}
          {#if imageStream && !preview}
            <MarkdownImage {imageStream} source={item.src} label={item.alt} />
          {:else}
            <p class="text-small text-muted">{item.alt}</p>
          {/if}
        {:else}
          {#snippet thumbnail()}
            <img
              class="max-h-80 max-w-full rounded-lg object-contain"
              src={item.src}
              alt={item.alt}
            />
          {/snippet}
          {#if preview}
            {@render thumbnail()}
          {:else}
            <ImageViewer url={item.src} label={item.alt}>{@render thumbnail()}</ImageViewer>
          {/if}
        {/if}
      {:else if item.kind === "Checklist"}
        {@const done = item.items.filter((entry, idx) =>
          isChecked(item.key, idx, entry.checked),
        ).length}
        <div class="grid min-w-0 grid-cols-1 gap-2">
          <div class="text-small text-muted tabular-nums">
            {done}/{item.items.length} done
          </div>
          <ul class="grid min-w-0 grid-cols-1 gap-1.5">
            {#each item.items as entry, idx (idx)}
              {@const checked = isChecked(item.key, idx, entry.checked)}
              <li class="min-w-0">
                {#if preview}
                  <span class={checked ? "text-muted line-through" : ""}>
                    [{checked ? "x" : " "}] {entry.label}
                  </span>
                {:else}
                  <label
                    class="flex min-h-8 cursor-pointer items-start gap-2.5 pointer-coarse:min-h-11"
                  >
                    <input
                      type="checkbox"
                      class="mt-1 size-4 shrink-0 accent-accent"
                      {checked}
                      onchange={() => toggleChecked(item.key, idx, entry.checked)}
                    />
                    <span class="min-w-0">
                      <span class={["block", checked && "text-muted line-through"]}
                        >{entry.label}</span
                      >
                      {#if entry.detail}
                        <span class="block text-small text-muted">{entry.detail}</span>
                      {/if}
                    </span>
                  </label>
                {/if}
              </li>
            {/each}
          </ul>
        </div>
      {:else if item.kind === "Sources"}
        <div class="flex flex-wrap items-center gap-x-3 gap-y-1.5">
          {#if item.links.length}
            <SharedSources sources={item.links} {preview} />
          {/if}
          {#if item.files.length}
            <div class="mt-2 flex flex-wrap items-center gap-2">
              {#if !item.links.length}<span class="text-muted">Sources</span>{/if}
              {#each item.files as file, idx (idx)}
                {#if preview}
                  <span>{file.label}</span>
                {:else}
                  <Button
                    variant="quiet"
                    onclick={() =>
                      triggerAction({ kind: "open_file", path: file.path, line: file.line })}
                  >
                    {file.label}
                  </Button>
                {/if}
              {/each}
            </div>
          {/if}
        </div>
      {:else if item.kind === "ActionButton"}
        {#if preview}
          <span class="font-medium">{item.label}</span>
        {:else}
          <Button class="max-w-full" onclick={() => triggerAction(item.action)}
            ><span class="whitespace-normal">{item.label}</span></Button
          >
        {/if}
      {:else if item.kind === "Metric"}
        <dl>
          <dt class="text-muted">{item.label}</dt>
          <dd class="text-2xl font-semibold tabular-nums">{item.value}</dd>
        </dl>
      {:else if item.kind === "Link"}
        <CardLinks links={[item.link]} {preview} />
      {:else if item.kind === "Display"}
        <FigureView embedded={item.figure} flat bare={!item.toolbar} {preview} />
      {:else if item.kind === "Empty"}
        <p class="text-muted">No matching rows</p>
      {:else if item.kind === "Details"}
        {#if preview}
          <h3 class="mb-2 font-semibold">{item.label}</h3>
          {@render stack(item.children)}
        {:else}
          <details class="group/disclosure">
            <summary
              class="flex min-h-8 items-center gap-2 font-medium pointer-coarse:min-h-11 {caret}"
              >{item.label}</summary
            >
            <div class="mt-1.5">{@render stack(item.children)}</div>
          </details>
        {/if}
      {:else if "target" in item}
        {@const { label, target } = item}
        {#if preview}
          <span class="font-medium">{label}</span>{#if "value" in item}: {amount(
              item.value,
              item.kind === "Slider" ? item.unit : "",
            )}{/if}
        {:else if item.kind === "Button"}
          <Button class="max-w-full" onclick={() => change(target, item.next)}
            ><span class="whitespace-normal">{label}</span></Button
          >
        {:else if item.kind === "Slider"}
          {@const value = amount(item.value, item.unit)}
          <label class="slider grid items-center gap-x-4 font-medium">
            <span>{label}</span>
            <input
              type="range"
              min={item.min}
              max={item.max}
              step={item.step}
              value={item.value}
              class="h-9 w-full min-w-0 cursor-pointer accent-accent pointer-coarse:h-11"
              aria-valuetext={value}
              oninput={(event) => {
                const el = event.currentTarget;
                if (!change(target, el.valueAsNumber)) el.valueAsNumber = item.value;
              }}
            />
            <span aria-hidden="true" class="text-right font-semibold text-accent-ink tabular-nums"
              >{value}</span
            >
          </label>
        {:else if item.kind === "Toggle"}
          <div class="flex items-center justify-between gap-3 font-medium">
            {label}
            <Switch {label} checked={item.value} onchange={(next) => change(target, next)} />
          </div>
        {:else if item.kind === "Input"}
          <Field {label}>
            <Input
              type="text"
              value={item.value}
              autocomplete="off"
              maxlength={2048}
              onkeydown={(event) => {
                // A local edit must not submit a surrounding question form.
                if (event.key === "Enter" && !event.isComposing) event.preventDefault();
              }}
              oninput={(event) => {
                const el = event.currentTarget;
                if (!change(target, el.value)) el.value = item.value;
              }}
            />
          </Field>
        {:else}
          {@const value = String(item.options.indexOf(item.value))}
          {@const choices = item.options.map((option, i) => ({
            value: String(i),
            label: String(option),
          }))}
          {@const onchange = (next: string) => change(target, item.options[Number(next)])}
          <div class="grid min-w-0 grid-cols-1 gap-1.5">
            <span class="font-medium">{label}</span>
            {#if item.kind === "Select" || choices.length > 6}
              <Picker {label} {value} groups={[{ choices }]} {onchange} confirmed />
            {:else}
              <RadioChoices
                {label}
                {value}
                options={choices.map((c) => c.value)}
                {onchange}
                rows={choices.length > 4 || choices.some((c) => c.label.length > 16)}
              >
                {#snippet children(index)}{choices[Number(index)].label}{/snippet}
              </RadioChoices>
            {/if}
          </div>
        {/if}
      {/if}
    </div>
  {/each}
{/snippet}

<div data-intelligent-ui class="@container grid min-w-0 grid-cols-1 gap-2">
  {@render stack(frame.nodes)}
  {#if rejected}
    <p role="status" class="text-negative">Couldn’t apply that value. Try a different one.</p>
  {/if}
</div>

<style>
  .columns {
    grid-template-columns: repeat(
      auto-fit,
      minmax(min(100%, max(10rem, calc((100% + 0.75rem) / var(--columns) - 0.75rem))), 1fr)
    );
  }
  .row > div:not([data-kind="Badge"], [data-kind="Button"]) {
    flex: 1 1 11rem;
  }
  .slider {
    grid-template-columns: fit-content(40%) minmax(5rem, 1fr) fit-content(30%);
  }
  @container (width < 22rem) {
    .slider {
      grid-template-columns: 1fr auto;
    }
    .slider input {
      grid-row: 2;
      grid-column: span 2;
    }
  }
</style>
