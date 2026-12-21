<script lang="ts">
  import { tick, untrack } from "svelte";
  import Code from "./Code.svelte";
  import { atomicAttachmentInput, type PendingAttachment } from "./attachments";
  import {
    continueLine,
    hasFormatting,
    markersChanged,
    hasAttachmentPlaceholder,
    readDraft,
    renderDraft,
  } from "./draft-editor";

  let {
    id,
    label,
    value = $bindable(""),
    composing = $bindable(false),
    items,
    class: className,
    style,
    disabled,
    shell = false,
    placeholder,
    describedby,
    keyshortcuts,
    onkeydown,
    onpaste,
    onselection,
  }: {
    id: string;
    label: string;
    value?: string;
    composing?: boolean;
    items: PendingAttachment[];
    class: string | (string | false | undefined)[];
    style?: string;
    disabled: boolean;
    shell?: boolean;
    placeholder: string;
    describedby?: string;
    keyshortcuts?: string;
    onkeydown: (event: KeyboardEvent) => void;
    onpaste: (event: ClipboardEvent) => void;
    onselection?: (start: number, end: number) => void;
  } = $props();

  const rich = $derived(!shell && (hasAttachmentPlaceholder(items) || hasFormatting(value)));
  // Keep the routing prefix in the saved draft, never in the editable command.
  const visible = $derived(shell ? value.slice(1) : value);
  const command = $derived(shell ? visible : "");
  const shellText = "whitespace-pre-wrap wrap-break-word font-mono [scrollbar-gutter:stable]";
  let syntax = $state<HTMLPreElement>();
  let selectedText = $state(false);
  let textarea = $state<HTMLTextAreaElement>();
  let host = $state<HTMLDivElement>();
  let rendered: { host: HTMLDivElement; text: string; items: PendingAttachment[] } | undefined;
  let takeFocus: { start: number; end: number } | undefined;

  $effect.pre(() => {
    const nextIsRich = rich;
    const active = document.activeElement;
    takeFocus = untrack(() => {
      if (nextIsRich && textarea && active === textarea)
        return { start: textarea.selectionStart, end: textarea.selectionEnd };
      if (!nextIsRich && host && active === host) return richSelection();
    });
  });

  $effect(() => {
    const field = host;
    if (
      field &&
      (rendered?.host !== field || rendered.text !== value || rendered.items !== items)
    ) {
      renderDraft(field, value, items);
      rendered = { host: field, text: value, items };
      if (document.activeElement === field) setSelectionRange(value.length, value.length);
    }
    if (takeFocus) {
      const { start, end } = takeFocus;
      takeFocus = undefined;
      focus();
      setSelectionRange(start, end);
    }
  });

  export function focus() {
    (host ?? textarea)?.focus();
  }

  function richSelection(draft = host && readDraft(host)) {
    const selection = document.getSelection();
    if (!draft || !selection?.anchorNode || !selection.focusNode) return;
    const anchor = draft.offset(selection.anchorNode, selection.anchorOffset);
    const extent = draft.offset(selection.focusNode, selection.focusOffset);
    if (anchor !== undefined && extent !== undefined)
      return { start: Math.min(anchor, extent), end: Math.max(anchor, extent) };
  }

  export function selectionStart() {
    return textarea?.selectionStart ?? richSelection()?.start ?? value.length;
  }

  export function setSelectionRange(start: number, end: number) {
    if (textarea) textarea.setSelectionRange(start, end);
    else if (host) {
      const draft = readDraft(host);
      document.getSelection()?.setBaseAndExtent(...draft.point(start), ...draft.point(end));
    }
  }

  function reportTextareaSelection() {
    if (!textarea) return;
    selectedText = textarea.selectionStart !== textarea.selectionEnd;
    onselection?.(textarea.selectionStart, textarea.selectionEnd);
  }

  function reportRichSelection() {
    if (host && document.activeElement === host && onselection) {
      const selection = richSelection();
      if (selection) onselection(selection.start, selection.end);
    }
  }

  function key(event: KeyboardEvent) {
    onkeydown(event);
    if (
      !event.defaultPrevented &&
      event.key === "Enter" &&
      !event.isComposing &&
      event.keyCode !== 229
    )
      breakLine(event);
  }

  function beforeBreak(event: InputEvent) {
    if (
      shell ||
      event.isComposing ||
      !event.cancelable ||
      !["insertParagraph", "insertLineBreak"].includes(event.inputType)
    )
      return;
    breakLine(event);
  }
  function breakLine(event: Event) {
    if (shell || composing) return;
    const selection = textarea
      ? { start: textarea.selectionStart, end: textarea.selectionEnd }
      : richSelection();
    if (!selection || selection.start !== selection.end) return;
    const next = continueLine(value, selection.start);
    if (!next) return;
    event.preventDefault();
    value = next.value;
    void tick().then(() => {
      setSelectionRange(next.caret, next.caret);
      onselection?.(next.caret, next.caret);
      const node = host ?? textarea;
      if (node && next.caret === value.length) node.scrollTop = node.scrollHeight;
    });
  }

  function onRichInput(event: Event & { currentTarget: HTMLDivElement }) {
    const field = event.currentTarget;
    const draft = readDraft(field);
    const selection = richSelection(draft);
    rendered = { host: field, text: draft.text, items };
    value = draft.text;
    if (selection && !composing && markersChanged(field, draft)) {
      renderDraft(field, value, items);
      setSelectionRange(selection.start, selection.end);
    }
    if (selection) onselection?.(selection.start, selection.end);
  }
</script>

<svelte:document onselectionchange={reportRichSelection} />
<label class="sr-only" id={id + "-label"} for={rich ? undefined : id}>{label}</label>
{#if rich}
  <div
    {id}
    data-slot="input-group-control"
    data-placeholder={!value ? placeholder : undefined}
    class={[className, "overflow-auto whitespace-pre-wrap wrap-anywhere"]}
    {style}
    bind:this={host}
    contenteditable={disabled ? "false" : "plaintext-only"}
    tabindex={disabled ? -1 : 0}
    role="textbox"
    aria-labelledby={id + "-label"}
    aria-multiline="true"
    aria-disabled={disabled}
    aria-placeholder={placeholder}
    aria-describedby={describedby}
    aria-keyshortcuts={keyshortcuts}
    onbeforeinput={beforeBreak}
    oninput={onRichInput}
    oncompositionstart={() => (composing = true)}
    oncompositionend={() => (composing = false)}
    onkeydown={key}
    {onpaste}
  ></div>
{:else}
  {#if command}
    <pre
      class={[
        className,
        shellText,
        "pointer-events-none absolute inset-0 overflow-hidden forced-colors:hidden",
        selectedText && "invisible",
      ]}
      aria-hidden="true"
      bind:this={syntax}><Code
        code={command.endsWith("\n") ? command + " " : command}
        lang="bash"
      /></pre>
  {/if}
  <textarea
    {id}
    data-slot="input-group-control"
    class={[
      className,
      "relative",
      shell && [shellText, "overflow-x-hidden overflow-y-auto"],
      !!command && !selectedText && "shell-highlighted",
    ]}
    {style}
    bind:this={textarea}
    bind:value={() => visible, (next) => (value = shell ? "!" + next : next)}
    use:atomicAttachmentInput={() => ({ text: visible, items })}
    onbeforeinput={(event) => {
      beforeBreak(event);
      if (
        shell &&
        !event.isComposing &&
        event.inputType === "deleteContentBackward" &&
        event.currentTarget.selectionEnd === 0
      ) {
        event.preventDefault();
        value = visible;
      }
    }}
    aria-describedby={describedby}
    aria-keyshortcuts={keyshortcuts}
    oninput={reportTextareaSelection}
    oncompositionstart={() => (composing = true)}
    oncompositionend={() => (composing = false)}
    onselect={reportTextareaSelection}
    onselectionchange={reportTextareaSelection}
    onkeydown={key}
    {onpaste}
    onscroll={({ currentTarget }) => {
      if (syntax) {
        syntax.scrollTop = currentTarget.scrollTop;
        syntax.scrollLeft = currentTarget.scrollLeft;
      }
    }}
    rows="2"
    {disabled}
    {placeholder}></textarea>
{/if}

<style>
  [contenteditable] :global([data-marker]) {
    display: inline-block;
    min-width: 1.55em;
    text-align: right;
    margin-right: 0.25em;
    font-variant-numeric: tabular-nums;
  }
  [contenteditable] :global([data-marker="bullet"]),
  [contenteditable] :global([data-marker="quote"]) {
    color: transparent;
    position: relative;
    caret-color: var(--text);
  }
  [contenteditable] :global([data-marker="bullet"])::after,
  [contenteditable] :global([data-marker="quote"])::after {
    content: "";
    position: absolute;
    right: 0.15em;
    top: 50%;
    transform: translateY(-50%);
    background: var(--text);
    width: 0.32em;
    height: 0.32em;
    border-radius: 999px;
  }
  [contenteditable] :global([data-marker="quote"]) {
    min-width: 0.5em;
  }
  [contenteditable] :global([data-marker="quote"])::after {
    width: 3px;
    height: 1.35em;
    opacity: 0.55;
  }

  .shell-highlighted {
    color: transparent;
    caret-color: var(--text);
  }

  @media (forced-colors: active) {
    .shell-highlighted {
      color: CanvasText;
      caret-color: CanvasText;
    }
  }

  [data-placeholder]::before {
    content: attr(data-placeholder);
    position: absolute;
    pointer-events: none;
    color: var(--muted);
  }
</style>
