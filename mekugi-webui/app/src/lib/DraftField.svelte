<script lang="ts">
  import { untrack } from "svelte";
  import { closeHistory } from "prosemirror-history";
  import { TextSelection } from "prosemirror-state";
  import { EditorView } from "prosemirror-view";
  import Code from "./Code.svelte";
  import {
    attachmentPlaceholder,
    atomicAttachmentInput,
    type PendingAttachment,
  } from "./attachments";
  import {
    createEditorState,
    docMatchesAtomicTokens,
    handleSmartPaste,
    isCodeFenceLine,
    isDocEmpty,
    isInsideCodeBlock,
    parseMarkdownToDoc,
    serializeDoc,
    type DraftSkill,
    type SerializedDraft,
  } from "./draft-editor";

  let {
    id,
    label,
    value = $bindable(""),
    composing = $bindable(false),
    items = $bindable(),
    skills = [],
    class: className,
    style,
    disabled,
    shell = false,
    placeholder,
    describedby,
    keyshortcuts,
    onkeydown,
    onselection,
  }: {
    id: string;
    label: string;
    value?: string;
    composing?: boolean;
    items: PendingAttachment[];
    skills?: readonly DraftSkill[];
    class: string | (string | false | undefined)[];
    style?: string;
    disabled: boolean;
    shell?: boolean;
    placeholder: string;
    describedby?: string;
    keyshortcuts?: string;
    onkeydown: (event: KeyboardEvent) => void;
    onselection?: (start: number, end: number) => void;
  } = $props();

  const touch = matchMedia("(pointer: coarse)").matches;
  // Keep the routing prefix in the saved draft, never in the editable command.
  const visible = $derived(shell ? value.slice(1) : value);
  const command = $derived(shell ? visible : "");
  const shellText = "whitespace-pre-wrap wrap-break-word font-mono [scrollbar-gutter:stable]";

  let syntax = $state<HTMLPreElement>();
  let selectedText = $state(false);
  let textarea = $state<HTMLTextAreaElement>();
  let mount = $state<HTMLDivElement>();
  let view: EditorView | undefined;
  let lastSerialized: SerializedDraft | undefined;
  let lastSyncedText = "";
  let takeFocus: { start: number; end: number } | undefined;

  function flattenClass(cls: string | (string | false | undefined)[]): string {
    if (typeof cls === "string") return cls;
    return cls.filter(Boolean).join(" ");
  }

  function editorAttributes(empty: boolean): Record<string, string> {
    const attrs: Record<string, string> = {
      id,
      "data-slot": "input-group-control",
      role: "textbox",
      "aria-labelledby": id + "-label",
      "aria-multiline": "true",
      "aria-disabled": String(disabled),
      "aria-placeholder": placeholder,
      tabindex: disabled ? "-1" : "0",
      class: [
        flattenClass(className),
        "draft-prose relative overflow-auto wrap-anywhere focus:outline-none",
        empty ? "is-empty" : "",
      ]
        .filter(Boolean)
        .join(" "),
    };
    if (empty && placeholder) attrs["data-placeholder"] = placeholder;
    if (style) attrs.style = style;
    if (describedby) attrs["aria-describedby"] = describedby;
    if (keyshortcuts) attrs["aria-keyshortcuts"] = keyshortcuts;
    return attrs;
  }

  $effect.pre(() => {
    const nextShell = shell;
    const active = document.activeElement;
    takeFocus = untrack(() => {
      if (nextShell && view && (active === view.dom || view.dom.contains(active))) {
        return { start: 0, end: 0 };
      }
      if (!nextShell && textarea && active === textarea) {
        return { start: textarea.selectionStart, end: textarea.selectionEnd };
      }
    });
  });

  // Mount and tear down ProseMirror when outside shell mode.
  $effect(() => {
    const host = mount;
    if (shell || !host) return;

    // EditorView invokes editable() and attributes() synchronously during construction;
    // keep the entire setup untracked so prop changes update in place instead of
    // tearing down and recreating the ProseMirror view mid-session.
    const editorView = untrack(() => {
      const initialText = value;
      const initialItems = items;
      const initialSkills = skills;
      const state = createEditorState(initialText, initialItems, touch, initialSkills);
      lastSerialized = serializeDoc(state.doc);
      lastSyncedText = initialText;

      const nextView = new EditorView(host, {
        state,
        editable: () => !disabled,
        attributes: (editorState) => editorAttributes(isDocEmpty(editorState.doc)),
        handleDOMEvents: {
          compositionstart: () => {
            composing = true;
            return false;
          },
          compositionend: () => {
            composing = false;
            return false;
          },
          keydown: (currentView, event) => {
            if (event.isComposing || event.keyCode === 229) return false;
            // Inside a code block or closing a fence, plain Enter stays in the editor.
            const plainEnter =
              !touch &&
              event.key === "Enter" &&
              !event.shiftKey &&
              !event.metaKey &&
              !event.ctrlKey &&
              !event.altKey;
            if (
              plainEnter &&
              (isInsideCodeBlock(currentView.state) || isCodeFenceLine(currentView.state))
            ) {
              return false;
            }
            onkeydown(event);
            return event.defaultPrevented;
          },
        },
        handlePaste: handleSmartPaste,
        dispatchTransaction: (tr) => {
          const nextState = nextView.state.apply(tr);
          nextView.updateState(nextState);
          if (tr.docChanged) {
            const serialized = serializeDoc(nextState.doc);
            if (items.length || serialized.attachments.size) {
              // History restores the actual files. Clipboard markers only
              // carry labels, so preserve the local binding across cuts and
              // when a copy remains after deleting its original.
              const cut = tr.getMeta("uiEvent") === "cut";
              const next = [...serialized.attachments.values()];
              for (const item of items) {
                const token = attachmentPlaceholder(item);
                if (token && serialized.attachments.has(token)) continue;
                if (
                  !token ||
                  cut ||
                  !lastSerialized?.attachments.has(token) ||
                  serialized.text.includes(token)
                ) {
                  next.push(item);
                }
              }
              if (next.length !== items.length || next.some((item, i) => item.id !== items[i].id)) {
                items = next;
              }
            }
            lastSerialized = serialized;
            lastSyncedText = serialized.text;
            value = serialized.text;
          }
          const map = lastSerialized ?? serializeDoc(nextState.doc);
          const start = map.posToOffset(nextState.selection.from);
          const end = map.posToOffset(nextState.selection.to);
          onselection?.(start, end);
        },
      });

      view = nextView;

      if (takeFocus) {
        const { start, end } = takeFocus;
        takeFocus = undefined;
        nextView.focus();
        setSelectionRange(start, end);
      }

      return nextView;
    });

    return () => {
      editorView.destroy();
      if (view === editorView) view = undefined;
    };
  });

  // Sync external prop changes (value, items, skills, attributes) into the mounted ProseMirror view.
  $effect(() => {
    const currentView = view;
    const nextText = value;
    const nextItems = items;
    const nextSkills = skills;
    // Track reactive attribute props so ProseMirror refreshes DOM attributes when they change.
    void id;
    void disabled;
    void placeholder;
    void describedby;
    void keyshortcuts;
    void style;
    void className;

    if (!currentView || shell) return;

    untrack(() => {
      const textChanged = nextText !== lastSyncedText;
      const tokensChanged =
        !textChanged &&
        !docMatchesAtomicTokens(currentView.state.doc, nextText, nextItems, nextSkills);
      if (textChanged || tokensChanged) {
        const wasFocused = currentView.hasFocus();
        const prevMap = tokensChanged
          ? (lastSerialized ?? serializeDoc(currentView.state.doc))
          : undefined;
        const prevStart = prevMap
          ? prevMap.posToOffset(currentView.state.selection.from)
          : undefined;
        const prevEnd = prevMap ? prevMap.posToOffset(currentView.state.selection.to) : undefined;
        if (!nextText) {
          const fresh = createEditorState("", nextItems, touch, nextSkills);
          currentView.updateState(fresh);
          lastSerialized = serializeDoc(fresh.doc);
        } else {
          const nextDoc = parseMarkdownToDoc(nextText, nextItems, nextSkills);
          const tr = currentView.state.tr.replaceWith(
            0,
            currentView.state.doc.content.size,
            nextDoc.content,
          );
          // Keep external replacements (e.g. attaching a file) separate from
          // typing before them and an immediate Backspace after them.
          const replaced = currentView.state.apply(closeHistory(tr));
          const nextState = replaced.apply(closeHistory(replaced.tr));
          currentView.updateState(nextState);
          lastSerialized = serializeDoc(nextState.doc);
        }
        lastSyncedText = nextText;
        if (wasFocused) {
          if (prevStart !== undefined && prevEnd !== undefined && lastSerialized) {
            const from = Math.min(
              currentView.state.doc.content.size,
              Math.max(0, lastSerialized.offsetToPos(prevStart)),
            );
            const to = Math.min(
              currentView.state.doc.content.size,
              Math.max(0, lastSerialized.offsetToPos(prevEnd)),
            );
            const tr = currentView.state.tr.setSelection(
              TextSelection.between(
                currentView.state.doc.resolve(from),
                currentView.state.doc.resolve(to),
              ),
            );
            currentView.updateState(currentView.state.apply(tr));
          } else {
            const endPos = currentView.state.doc.content.size;
            const tr = currentView.state.tr.setSelection(
              TextSelection.near(currentView.state.doc.resolve(endPos), -1),
            );
            currentView.updateState(currentView.state.apply(tr));
          }
        }
      }

      currentView.setProps({
        editable: () => !disabled,
        attributes: (editorState) => editorAttributes(isDocEmpty(editorState.doc)),
      });
    });
  });

  // Handoff focus when entering shell mode.
  $effect(() => {
    if (shell && textarea && takeFocus) {
      const { start, end } = takeFocus;
      takeFocus = undefined;
      textarea.focus();
      textarea.setSelectionRange(start, end);
    }
  });

  export function insertDictation(text: string, caret = text.length) {
    if (!view || shell) return false;
    const { to } = view.state.selection;
    const tr = view.state.tr.insertText(text, to);
    tr.setSelection(TextSelection.near(tr.doc.resolve(to + Math.min(text.length, caret))));
    view.dispatch(tr.scrollIntoView());
    return true;
  }

  export function focus() {
    if (shell) textarea?.focus();
    else view?.focus();
  }

  export function dictationOffset() {
    if (!view) return value.length;
    const map = lastSerialized ?? serializeDoc(view.state.doc);
    return map.posToOffset(view.state.selection.to);
  }

  export function selectionStart() {
    if (shell && textarea) return textarea.selectionStart;
    if (view) {
      const map = lastSerialized ?? serializeDoc(view.state.doc);
      return map.posToOffset(view.state.selection.from);
    }
    return value.length;
  }

  export function setSelectionRange(start: number, end: number) {
    if (shell && textarea) {
      textarea.setSelectionRange(start, end);
    } else if (view) {
      const map = lastSerialized ?? serializeDoc(view.state.doc);
      const max = view.state.doc.content.size;
      const from = Math.min(max, Math.max(0, map.offsetToPos(start)));
      const to = Math.min(max, Math.max(0, map.offsetToPos(end)));
      const tr = view.state.tr.setSelection(
        TextSelection.between(view.state.doc.resolve(from), view.state.doc.resolve(to)),
      );
      view.updateState(view.state.apply(tr));
    }
  }

  function reportTextareaSelection() {
    if (!textarea) return;
    selectedText = textarea.selectionStart !== textarea.selectionEnd;
    onselection?.(textarea.selectionStart, textarea.selectionEnd);
  }
</script>

<label class="sr-only" id={id + "-label"} for={shell ? id : undefined}>{label}</label>
{#if !shell}
  <div bind:this={mount} class="draft-host min-w-0"></div>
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
  .draft-host :global(.ProseMirror) {
    caret-color: var(--accent);
    white-space: pre-wrap;
    white-space: break-spaces;
    word-wrap: break-word;
  }

  .draft-host :global(img.ProseMirror-separator) {
    display: inline !important;
    border: none !important;
    margin: 0 !important;
  }

  .draft-host :global(.ProseMirror-selectednode) {
    outline: 2px solid var(--accent);
    border-radius: 3px;
  }

  .draft-host :global(.ProseMirror.is-empty::before) {
    content: attr(data-placeholder);
    position: absolute;
    pointer-events: none;
    color: var(--muted);
  }

  .draft-host :global(.ProseMirror > * + *) {
    margin-top: 0.35em;
  }

  .draft-host :global(.ProseMirror p) {
    margin: 0;
  }

  .draft-host :global(.ProseMirror h1),
  .draft-host :global(.ProseMirror h2),
  .draft-host :global(.ProseMirror h3),
  .draft-host :global(.ProseMirror h4),
  .draft-host :global(.ProseMirror h5),
  .draft-host :global(.ProseMirror h6) {
    margin: 0;
    font-weight: 600;
    letter-spacing: -0.015em;
    color: var(--text);
  }

  .draft-host :global(.ProseMirror h1) {
    font-size: 1.25em;
    line-height: 1.35;
  }

  .draft-host :global(.ProseMirror h2) {
    font-size: 1.125em;
    line-height: 1.35;
  }

  .draft-host :global(.ProseMirror h3) {
    font-size: 1.03em;
    line-height: 1.35;
  }

  .draft-host :global(.ProseMirror ul),
  .draft-host :global(.ProseMirror ol) {
    margin: 0;
    padding-left: 1.5em;
  }

  .draft-host :global(.ProseMirror ul) {
    list-style-type: disc;
  }

  .draft-host :global(.ProseMirror ul ul) {
    list-style-type: circle;
  }

  .draft-host :global(.ProseMirror ul ul ul) {
    list-style-type: square;
  }

  .draft-host :global(.ProseMirror ol) {
    list-style-type: decimal;
  }

  .draft-host :global(.ProseMirror li > p) {
    margin: 0;
  }

  .draft-host :global(.ProseMirror blockquote) {
    margin: 0;
    border-left: 2px solid var(--control);
    padding-left: 0.75em;
    color: var(--muted);
  }

  .draft-host :global(.ProseMirror code) {
    font-family: var(--font-mono);
    font-size: 0.9em;
    border-radius: 3px;
    padding: 0.05em 0.28em;
    background: color-mix(in srgb, var(--text) 8%, transparent);
  }

  .draft-host :global(.ProseMirror pre) {
    margin: 0;
    overflow-x: auto;
    border-radius: 0.5rem;
    background: var(--raised);
    padding: 0.5rem 0.75rem;
    font-family: var(--font-mono);
    font-size: 0.85em;
    line-height: 1.45;
  }

  .draft-host :global(.ProseMirror pre[data-params]::before) {
    content: attr(data-params);
    display: block;
    margin-bottom: 0.25rem;
    font-family: var(--font-sans);
    font-size: 0.72rem;
    font-weight: 500;
    color: var(--muted);
    user-select: none;
  }

  .draft-host :global(.ProseMirror pre code) {
    background: transparent;
    padding: 0;
    font-size: inherit;
    border-radius: 0;
  }

  .draft-host :global(.ProseMirror strong) {
    font-weight: 600;
  }

  .draft-host :global(.ProseMirror em) {
    font-style: italic;
  }

  .draft-host :global(.ProseMirror s) {
    text-decoration: line-through;
    opacity: 0.75;
  }

  .draft-host :global(.ProseMirror a) {
    color: var(--md-code);
    text-decoration: underline;
    text-underline-offset: 2px;
  }

  .draft-host :global(.ProseMirror hr) {
    border: 0;
    border-top: 1px solid var(--rule);
    margin: 0.5em 0;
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
</style>
