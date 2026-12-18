<script lang="ts">
  import { untrack } from "svelte";
  import Code from "./Code.svelte";
  import { atomicAttachmentInput, type PendingAttachment } from "./attachments";
  import { hasAttachmentPlaceholder, readDraft, renderDraft } from "./draft-editor";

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

  const rich = $derived(!shell && hasAttachmentPlaceholder(items));
  // Keep the routing prefix in the saved draft, never in the editable command.
  const visible = $derived(shell ? value.slice(1) : value);
  const command = $derived(shell ? visible : "");
  const shellText = "whitespace-pre-wrap wrap-break-word font-mono [scrollbar-gutter:stable]";
  let syntax = $state<HTMLPreElement>();
  let selectedText = $state(false);
  let textarea = $state<HTMLTextAreaElement>();
  let host = $state<HTMLDivElement>();
  let rendered: { host: HTMLDivElement; text: string; items: PendingAttachment[] } | undefined;
  let takeFocus = false;

  $effect.pre(() => {
    const nextIsRich = rich;
    const active = document.activeElement;
    takeFocus = untrack(() => active === (nextIsRich ? textarea : host));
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
      takeFocus = false;
      focus();
      setSelectionRange(value.length, value.length);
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

  function onRichInput(event: Event & { currentTarget: HTMLDivElement }) {
    const field = event.currentTarget;
    const draft = readDraft(field);
    rendered = { host: field, text: draft.text, items };
    value = draft.text;
    const selection = richSelection(draft);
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
    oninput={onRichInput}
    oncompositionstart={() => (composing = true)}
    oncompositionend={() => (composing = false)}
    {onkeydown}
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
    {onkeydown}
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
