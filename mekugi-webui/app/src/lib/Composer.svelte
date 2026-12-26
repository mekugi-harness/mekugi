<script lang="ts">
  import {
    readImageFileAsAcpDraft,
    type AcpDraftImage,
    type AcpDraftTextAttachment,
  } from "./acp.svelte";
  import type { AcpStreamAdapter } from "./acp-stream.svelte";
  import Plus from "@lucide/svelte/icons/plus";
  import ArrowUp from "@lucide/svelte/icons/arrow-up";
  import Alert from "./ui/Alert.svelte";
  import { onDestroy, tick, untrack } from "svelte";
  import Attachments from "./Attachments.svelte";
  import {
    activeAttachments,
    attachmentPlaceholder,
    attachmentRanges,
    imageAttachment,
    labelAttachment,
    prepareAttachments,
    referenceLabel,
    resolveDeferredPathAttachments,
    submissionAttachments,
    type InitialInput,
    type PendingAttachment,
  } from "./attachments";
  import ComposerPresets from "./ComposerPresets.svelte";
  import Mic from "@lucide/svelte/icons/mic";
  import { Dictation, dictationShortcut, type VoiceControls } from "./dictation.svelte";
  import ComposerError from "./ComposerError.svelte";
  import DraftField from "./DraftField.svelte";
  import { hub, type Machine } from "./hub.svelte";
  import CompletionMenu from "./CompletionMenu.svelte";
  import type {
    Attachment,
    ComposerPreset,
    Input,
    Model,
    ThreadPresetsListResponse,
  } from "./protocol";

  import Rewind from "./Rewind.svelte";
  import { semantic, skillsAfterEdit, type SelectedSkill } from "./semantic.svelte";
  import { streams } from "./stream.svelte";
  import { consumeMessage, view } from "./view.svelte";
  import { errorText, newIdentity } from "./transport";
  import ContextRing from "./ContextRing.svelte";
  import ThreadActivity from "./ThreadActivity.svelte";
  import ThreadSettings from "./ThreadSettings.svelte";
  import Button from "./ui/Button.svelte";
  import ComposerCard from "./ui/ComposerCard.svelte";
  import Dialog from "./ui/Dialog.svelte";
  import RadioChoices from "./ui/RadioChoices.svelte";
  import * as InputGroup from "./ui/input-group";
  import * as DropdownMenu from "./ui/dropdown-menu";
  import MenuItem from "./ui/MenuItem.svelte";
  import Tag from "./ui/Tag.svelte";
  import { composerText, kbd } from "./ui/styles";

  let {
    machine,
    thread,
    input,
    now = Date.now(),
    agent = "/root",
    role,
    initial,
    oninitial,
    oneOffOpen,
    inOneOff,
    ononeoff,
    onarchive,
    oncontext,
    asking = false,
    unavailable,
    acpStream,
    speech = new Dictation(() => machine, dictationTarget, applyDictation),
  }: {
    machine: Machine;
    thread: string;
    input?: Input;
    now?: number;
    agent?: string;
    role?: string;
    initial?: InitialInput;
    oninitial: () => void;
    oneOffOpen: boolean;
    inOneOff: boolean;
    ononeoff: (draft: Omit<InitialInput, "started" | "onstarted">) => Promise<string | undefined>;
    onarchive: () => Promise<string | undefined>;
    oncontext?: () => void;
    asking?: boolean;
    unavailable?: string;
    acpStream?: AcpStreamAdapter;
    speech?: VoiceControls;
  } = $props();

  const stream = $derived(streams.current);
  const activeStream = $derived(acpStream ?? stream);
  const bound = $derived(
    acpStream
      ? acpStream.machine === machine && acpStream.threadId === thread
      : semantic.machine === machine &&
          semantic.threadId === thread &&
          stream.machine === machine &&
          stream.threadId === thread,
  );
  let editor = $derived(semantic.editor(machine, thread));
  let text = $state("");
  let items = $state<PendingAttachment[]>([]);
  let skills = $state<SelectedSkill[]>([]);
  let pathing = $state(false);
  let sending = $state(false);
  let submitted = $state<ReturnType<typeof semantic.editor>>();
  let overwrite = $state<{ source: "queue" | "recovery"; id: string }>();
  let progress = $state("");
  // Keep a reported error only until this draft changes.
  let error = $derived.by((): string | undefined => {
    void editor;
    void text;
    void items;
    return undefined;
  });
  let settingsError = $state<string>();
  let tray = $state<ReturnType<typeof Attachments>>();
  let field = $state<ReturnType<typeof DraftField>>();
  let controller = $state<AbortController>();
  let fileRequest = $state<AbortController>();
  let archiveTarget = $state<{ thread: string; pending: boolean; error?: string }>();
  let rewindThread = $state<string>();
  let replacing = $state(false);
  let threadModels = $state.raw<Model[]>([]);
  let modelsLoaded = $state(false);
  let persistentPicker = $state<{
    thread: string;
    machine: Machine;
    models: Model[];
    selected: string;
    pending: boolean;
    error?: string;
  }>();
  let presetDialog = $state<{ thread: string; machine: Machine; seed: string }>();
  let presetCatalog = $state.raw<{
    thread: string;
    machine: Machine;
    slots: ThreadPresetsListResponse["presets"];
  }>();
  let presetError = $state<string>();
  let readingPresets = $state(false);
  const touch = matchMedia("(pointer: coarse)").matches;
  const shell = $derived(!acpStream && text.startsWith("!"));
  const command = $derived(shell ? text.slice(1) : "");
  const addressee = $derived(
    acpStream ? acpStream.agentLabel : inOneOff ? "One-off" : stream.label(agent),
  );

  $effect(() => {
    const current = editor;
    untrack(() => {
      text = current.text;
      items = current.items;
      skills = current.skills;
      overwrite = undefined;
      archiveTarget = undefined;
      replacing = false;
      persistentPicker = undefined;
      presetDialog = undefined;
      fileRequest?.abort();
      fileRequest = undefined;
    });
  });

  $effect(() => {
    if (!view.message || view.machine !== machine.id) return;
    const matchesTarget = acpStream
      ? view.acpAgent === acpStream.agentId && view.acpSession === thread
      : view.session === thread;
    if (!matchesTarget) return;
    untrack(() => {
      const prefill = consumeMessage();
      if (prefill && !text.trim()) {
        text = prefill;
        editor.text = prefill;
      }
    });
  });

  $effect(() => {
    if (stream.session?.thread === thread && stream.session.effort) {
      semantic.rememberEffortBeforePersistent(stream.session.effort);
    }
  });

  $effect(() => {
    const nextSkills = skillsAfterEdit(editor.text, text, skills);
    if (nextSkills !== skills) skills = nextSkills;
    editor.skills = nextSkills;
    editor.text = text;
    editor.items = items;
    if (!text && !items.length) editor.restored = undefined;
  });

  // Deliver the first message once the new stream and input target are ready.
  $effect(() => {
    const first = initial;
    const target = first?.started.thread.id;
    if (
      !first ||
      sending ||
      fileRequest ||
      target !== thread ||
      stream.session?.thread !== target ||
      !bound ||
      semantic.connection !== "open" ||
      semantic.awaitingHookReview ||
      unavailable
    )
      return;
    untrack(() => {
      oninitial();
      text = first.text;
      items = [...first.items];
      editor.text = first.text;
      skills = first.skills ?? [];
      editor.skills = skills;
      if (first.draftError) {
        error = first.draftError;
        return;
      }
      void send(false, first.attachments, false, first.onstarted);
    });
  });

  onDestroy(() => {
    controller?.abort();
    fileRequest?.abort();
  });

  const disabled = $derived(
    !bound ||
      (acpStream
        ? !!unavailable || sending || acpStream.connection !== "open"
        : semantic.taking === editor ||
          !!unavailable ||
          sending ||
          semantic.connection !== "open" ||
          semantic.awaitingHookReview),
  );
  const stoppable = $derived(
    acpStream ? acpStream.activeTurn : !!input?.stoppable || !!stream.activeTurnId,
  );
  const notice = $derived(
    unavailable ? undefined : (activeStream.retryNotice ?? activeStream.notice),
  );
  let composing = $state(false);
  function dictationTarget() {
    if (shell || disabled || asking || !thread) return;
    if (acpStream) {
      const { agentKind, agentId, threadId } = acpStream;
      if (agentKind === "gemini") return { agentId, sessionId: threadId };
      return agentKind === "agy" ? { agentId } : undefined;
    }
    return { thread };
  }
  function applyDictation(value: string, submit: boolean, caret?: number) {
    if (!field?.insertDictation(value, caret)) return;
    if (submit && canSend && !/^[!/]/.test(text.trimStart())) void send();
  }
  const prediction = $derived(
    !acpStream && !inOneOff && !text && !composing && !disabled && !asking && !stoppable
      ? semantic.prediction
      : undefined,
  );
  const activeItems = $derived(activeAttachments(text, items));
  const presetsAvailable = $derived(
    !acpStream &&
      !inOneOff &&
      !asking &&
      agent === "/root" &&
      stream.session?.thread === thread &&
      stream.family?.root === thread,
  );
  const presetOpen = $derived(
    presetsAvailable && presetDialog?.thread === thread && presetDialog.machine === machine,
  );
  const presetSlots = $derived(
    presetCatalog?.thread === thread && presetCatalog.machine === machine
      ? presetCatalog.slots
      : undefined,
  );
  const sendable = $derived(!disabled && !fileRequest && !tray?.checkingPath());
  const canSend = $derived(
    !speech.phase && sendable && (shell ? !!command.trim() : !!text.trim() || !!activeItems.length),
  );

  let menu = $state<ReturnType<typeof CompletionMenu>>();
  let caret = $state<number>();
  let wantsSkills = $state(false);

  const wantsPresets = $derived(presetOpen || wantsSkills);
  $effect(() => {
    const owner = machine;
    const threadId = thread;
    void presetOpen; // Opening management refreshes the slots before editing.
    if (!wantsPresets || !presetsAvailable || owner.connection !== "open") {
      readingPresets = false;
      return;
    }
    const request = new AbortController();
    readingPresets = true;
    presetError = undefined;
    void owner
      .request<ThreadPresetsListResponse>(
        "thread/presets/list",
        { threadId },
        { signal: request.signal },
      )
      .then(({ presets }) => {
        if (!request.signal.aborted)
          presetCatalog = { machine: owner, thread: threadId, slots: presets };
      })
      .catch((failure) => {
        if (!request.signal.aborted) presetError = errorText(failure);
      })
      .finally(() => {
        if (!request.signal.aborted) readingPresets = false;
      });
    return () => request.abort();
  });

  function presetSaved(
    target: NonNullable<typeof presetDialog>,
    slot: number,
    preset: ComposerPreset | null,
  ) {
    if (target.machine !== machine || target.thread !== thread) return;
    const slots = { ...presetSlots };
    if (preset) slots[slot] = preset;
    else delete slots[slot];
    presetCatalog = { machine, thread, slots };
  }

  export function addReference(value: string, description: string, source: string) {
    if (disabled || shell || !value.trim()) return false;
    const labels = new Set(items.map(referenceLabel));
    let placeholder = `[Selected ${description}]`;
    for (let number = 2; labels.has(placeholder) || text.includes(placeholder); number++) {
      placeholder = `[Selected ${description} ${number}]`;
    }
    let at = field?.selectionStart() ?? text.length;
    for (const { start, end } of attachmentRanges(text, items)) {
      if (start < at && at < end) at = end;
    }
    const before = text.slice(0, at);
    const after = text.slice(at);
    const insert = (before && !/\s$/.test(before) ? " " : "") + placeholder + " ";
    text = before + insert + after;
    items = [
      ...items,
      {
        id: newIdentity(),
        file: new File([value], description),
        reference: source,
        placeholder,
      },
    ];
    caret = at + insert.length;
    void tick().then(() => {
      field?.focus();
      field?.setSelectionRange(at + insert.length, at + insert.length);
    });
    return true;
  }

  function stripAttachmentPlaceholder(src: string, placeholder: string | undefined): string {
    if (!placeholder) return src;
    const idx = src.indexOf(placeholder);
    if (idx < 0) return src;
    const before = src.slice(0, idx);
    const after = src.slice(idx + placeholder.length);
    if (before.endsWith(" ") && after.startsWith(" ")) return before + after.slice(1);
    if ((!before || before.endsWith("\n")) && after.startsWith(" ")) return before + after.slice(1);
    if (before.endsWith(" ") && (!after || after.startsWith("\n")))
      return before.slice(0, -1) + after;
    return before + after;
  }

  async function send(
    queue = false,
    prepared?: Attachment[],
    replace = false,
    onStarted?: InitialInput["onstarted"],
  ) {
    if (controller || fileRequest || tray?.checkingPath() || !bound) return;
    if (speech.phase) return;
    let bodyText = text;
    const itemCount = prepared?.length ?? activeItems.length;
    if (!bodyText.trim() && !itemCount) return;
    if (acpStream) {
      const pending = new AbortController();
      controller = pending;
      sending = true;
      progress = "Sending…";
      error = undefined;
      const origin = editor;
      const activeDraftItems = activeAttachments(bodyText, items);
      try {
        const images: AcpDraftImage[] = [];
        const textAttachments: AcpDraftTextAttachment[] = [];
        let cleanedText = bodyText;
        const utf8Decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
        for (const item of activeDraftItems) {
          if (!("file" in item)) continue;
          const placeholder = attachmentPlaceholder(item);
          if (item.reference !== undefined) {
            textAttachments.push({
              name: item.file.name,
              text: await item.file.text(),
              source: item.reference,
            });
          } else if (imageAttachment(item)) {
            images.push(await readImageFileAsAcpDraft(item.file));
            cleanedText = stripAttachmentPlaceholder(cleanedText, placeholder);
          } else {
            if (item.file.size > 192 * 1024) {
              throw new Error(`${item.file.name} exceeds the 192 KiB text attachment limit.`);
            }
            const buf = await item.file.arrayBuffer();
            let decoded: string;
            try {
              decoded = utf8Decoder.decode(buf);
              if (decoded.includes("\0")) throw new Error("NUL");
            } catch {
              throw new Error(
                `${item.file.name}: only images and UTF-8 text files can be attached to ACP sessions.`,
              );
            }
            textAttachments.push({ name: item.file.name, text: decoded });
            cleanedText = stripAttachmentPlaceholder(cleanedText, placeholder);
          }
        }
        cleanedText = cleanedText.trim();
        if (!cleanedText && !images.length && !textAttachments.length) return;
        origin.text = "";
        origin.items = [];
        origin.skills = [];
        origin.restored = undefined;
        if (editor === origin) {
          text = "";
          items = [];
        }
        await acpStream.send(cleanedText, images, textAttachments, queue);
        await tick();
        if (editor === origin) field?.focus();
      } catch (failure) {
        if (!pending.signal.aborted && editor === origin) {
          error = failure instanceof Error ? failure.message : "Could not send message.";
        }
      } finally {
        sending = false;
        controller = undefined;
        progress = "";
      }
      return;
    }
    const pending = new AbortController();
    controller = pending;
    sending = true;
    progress = "Sending…";
    error = undefined;
    const origin = editor;
    const originThread = thread;
    const originMachine = machine;
    let draftItems = [...items];
    let openingDialog = false;
    const finishInDialog = () => {
      openingDialog = true;
      sending = false;
      progress = "";
    };
    const clear = () => {
      origin.text = "";
      origin.items = [];
      origin.skills = [];
      origin.restored = undefined;
      if (editor === origin) {
        text = "";
        items = [];
        skills = [];
      }
    };
    const readAttachments = async () => {
      const attachments =
        prepared ??
        (await prepareAttachments(
          submissionAttachments(bodyText, draftItems),
          pending.signal,
          (read, total) => {
            progress = total
              ? `Reading attachments: ${Math.round((read / total) * 100)}%`
              : "Preparing input…";
          },
        ));
      pending.signal.throwIfAborted();
      if (editor !== origin) throw new DOMException("Draft changed", "AbortError");
      progress = "Sending…";
      return attachments;
    };
    try {
      if (!prepared && draftItems.some((item) => "path" in item && item.deferred)) {
        progress = "Checking attachments…";
        const resolved = await resolveDeferredPathAttachments(
          { machine, thread },
          bodyText,
          draftItems,
          pending.signal,
        );
        pending.signal.throwIfAborted();
        if (editor !== origin) return;
        origin.text = resolved.text;
        origin.items = [...resolved.items];
        text = resolved.text;
        items = [...resolved.items];
        if (!resolved.ok) {
          error = resolved.error;
          return;
        }
        bodyText = resolved.text;
        draftItems = [...resolved.items];
        progress = "Sending…";
      }
      let recovered = false;
      const result = await semantic.sendInput(
        bodyText,
        { count: itemCount, read: readAttachments },
        {
          queue,
          restored: origin.restored,
          signal: pending.signal,
          skills: skillsAfterEdit(origin.text, bodyText, origin.skills),
          slashActions: {
            archive() {
              finishInDialog();
              openArchive();
              text = "";
            },
            rewind() {
              if (stoppable) return "Wait for the thread to be idle before rewinding.";
              finishInDialog();
              rewindThread = thread;
              text = "";
            },
            openContext() {
              finishInDialog();
              text = "";
              oncontext?.();
            },
            pickPersistentModel(models) {
              if (editor !== origin || thread !== originThread || machine !== originMachine) {
                return;
              }
              finishInDialog();
              const first = models[0];
              persistentPicker = {
                thread: originThread,
                machine: originMachine,
                models,
                selected: first?.id || first?.model || "",
                pending: false,
              };
              text = "";
            },
            async oneOff(task, read, oneOffSkills) {
              if (oneOffOpen && !replace) {
                finishInDialog();
                replacing = true;
                return;
              }
              return ononeoff({
                text: task,
                items: draftItems,
                attachments: await read(),
                skills: oneOffSkills,
              });
            },
          },
          onStarted,
          onSubmit: () => {
            submitted = origin;
            if (originThread) {
              const listing = originMachine.sessions?.find((s) => s.id === originThread);
              hub.focusThread(originMachine.id, originThread, listing);
              void hub.markRead(originMachine.id, originThread, listing, true);
            }
          },
          onRecovery: () => {
            recovered = true;
            clear();
          },
        },
      );
      if (result) {
        if (!recovered && editor === origin) error = result;
        return;
      }
      if (openingDialog) return;
      clear();
      await tick();
      if (editor === origin) field?.focus();
    } catch (failure) {
      if (!pending.signal.aborted && editor === origin) {
        error = failure instanceof Error ? failure.message : "Could not send message.";
      }
    } finally {
      sending = false;
      submitted = undefined;
      controller = undefined;
      progress = "";
    }
  }

  async function stop() {
    if (acpStream) {
      await acpStream.cancel();
      return;
    }
    error = await semantic.interrupt();
  }

  export function editMessage(source: "queue" | "recovery", id: string) {
    if (disabled || fileRequest || tray?.checkingPath()) return;
    if (text.length || activeItems.length) overwrite = { source, id };
    else void restoreMessage(source, id);
  }

  async function restoreMessage(source: "queue" | "recovery", id: string) {
    overwrite = undefined;
    const origin = editor;
    const owner = machine;
    const target = thread;
    if (acpStream && source === "queue") {
      try {
        const taken = await acpStream.takeQueued(id);
        if (!taken) return;
        let nextText = taken.text ?? "";
        const nextItems: PendingAttachment[] = [];
        for (let idx = 0; idx < (taken.images?.length ?? 0); idx++) {
          const img = taken.images![idx];
          const raw = atob(img.data);
          const bytes = new Uint8Array(raw.length);
          for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
          const ext = img.mimeType.split("/")[1] || "png";
          const file = new File([bytes], `image-${idx + 1}.${ext}`, { type: img.mimeType });
          const item: PendingAttachment = { id: newIdentity(), file, image: true };
          const label = labelAttachment(item, nextText);
          item.placeholder = label;
          nextText = nextText ? `${nextText} ${label}` : label;
          nextItems.push(item);
        }
        for (const att of taken.textAttachments ?? []) {
          const file = new File([att.text], att.name, { type: "text/plain" });
          const item: PendingAttachment = {
            id: newIdentity(),
            file,
            ...(att.source !== undefined ? { reference: att.source } : {}),
          };
          const label = labelAttachment(item, nextText);
          item.placeholder = label;
          nextText = nextText ? `${nextText} ${label}` : label;
          nextItems.push(item);
        }
        origin.text = nextText;
        origin.items = nextItems;
        origin.skills = [];
        if (editor === origin && machine === owner && thread === target) {
          text = nextText;
          items = nextItems;
          skills = [];
          error = undefined;
          await tick();
          caret = text.length;
          field?.focus();
          field?.setSelectionRange(text.length, text.length);
        }
      } catch (failure) {
        if (machine === owner && thread === target) error = errorText(failure, true);
      }
      return;
    }
    if (source === "queue") await semantic.editWaiting(id);
    else await semantic.recover(id, "edit");
    await tick();
    if (machine !== owner || thread !== target || editor === origin) return;
    error = undefined;
    caret = text.length;
    field?.focus();
    field?.setSelectionRange(text.length, text.length);
  }

  export function focus() {
    field?.focus();
  }

  export function openArchive() {
    archiveTarget = { thread, pending: false };
    error = undefined;
  }

  async function confirmArchive() {
    const target = archiveTarget;
    if (!target || target.pending || target.thread !== thread) return;
    target.pending = true;
    target.error = undefined;
    const failure = await onarchive();
    if (archiveTarget !== target) return;
    if (failure) {
      target.error = failure;
      target.pending = false;
    } else archiveTarget = undefined;
  }

  async function rewrite(next: string) {
    text = next;
    caret = next.length;
    error = undefined;
    await tick();
    field?.focus();
    field?.setSelectionRange(next.length, next.length);
  }

  function acceptPrediction() {
    if (prediction) void rewrite(prediction);
  }

  function recordSelection(start: number) {
    caret = start;
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.isComposing || event.keyCode === 229) return;
    if (menu?.handleKey(event)) return;
    if (
      prediction &&
      (event.key === "Tab" || event.key === "ArrowRight") &&
      !event.shiftKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey
    ) {
      event.preventDefault();
      acceptPrediction();
      return;
    }
    if (event.key === "Enter" && !event.shiftKey && !touch) {
      event.preventDefault();
      if (canSend) void send();
    } else if (
      event.key === "Tab" &&
      !event.shiftKey &&
      ((!acpStream && shell) || stoppable) &&
      canSend
    ) {
      event.preventDefault();
      void send(true);
    }
  }
</script>

<div class="@container mx-auto w-full max-w-column px-6 pt-2 pb-4 max-sm:px-4 max-sm:pb-safe-2">
  {#if error}
    <div class="mb-2">
      <ComposerError bind:error focus={() => field?.focus()} />
    </div>
  {/if}
  <CompletionMenu
    bind:this={menu}
    {machine}
    {field}
    bind:text
    bind:items
    {skills}
    bind:caret
    bind:fileRequest
    bind:error
    thread={acpStream ? undefined : thread}
    disabled={disabled || !!speech.phase}
    bind:wantsSkills
    {presetsAvailable}
    {presetSlots}
    acpMode={Boolean(acpStream)}
    acpCommands={acpStream?.projection?.availableCommands}
    acpSearchFiles={acpStream ? (q, signal) => acpStream.searchFiles(q, signal) : undefined}
    workspace={acpStream ? acpStream.session.workspace : stream.session?.workspace}
    effort={acpStream ? undefined : stream.session?.effort}
    models={!acpStream && modelsLoaded ? threadModels : undefined}
    onskill={(replacement, skill) => {
      skills = [...skillsAfterEdit(editor.text, replacement, skills), skill];
      editor.skills = skills;
      editor.text = replacement;
    }}
  />
  <p
    class="mb-1.5 truncate px-1 text-small text-muted"
    class:sr-only={(acpStream || !semantic.away) && !progress}
    role="status"
  >
    {!acpStream && semantic.away ? "Away" : ""}{!acpStream && semantic.away && progress
      ? " · "
      : ""}{progress}
  </p>
  <ThreadActivity stream={activeStream as never} {machine} {now} {asking} />
  <ComposerCard
    {speech}
    {sendable}
    draft={text}
    offset={speech.phase ? (field?.dictationOffset() ?? text.length) : 0}
    focus={() => field?.focus()}
    {shell}
    accepts={!disabled && !shell}
    onfiles={(files) => tray?.add(files)}
    onsubmit={() => void send()}
  >
    <Attachments
      bind:this={tray}
      bind:items
      bind:text
      bind:pathing
      machine={machine.label}
      previewTarget={acpStream ? undefined : { machine, thread }}
      disabled={disabled || shell}
    />
    <InputGroup.Addon
      align="block-end"
      class="cursor-default px-2.5 py-1.5 text-body font-normal select-auto touch:[&_button]:min-h-11 touch:[&_button]:min-w-11"
    >
      <div class="writing">
        <div class="draft flex min-h-[3.15rem] max-sm:min-h-11 min-w-0 items-start">
          <div class="relative min-w-0 flex-1">
            {#if prediction}
              <span
                id="composer-prediction"
                class="pointer-events-none absolute inset-x-0 top-3 truncate px-4 text-base leading-(--text-base--line-height) text-muted max-sm:px-3.5"
              >
                {prediction}
              </span>
            {/if}
            <DraftField
              id="composer-text"
              label={shell ? "Shell command" : `Message ${addressee}`}
              bind:this={field}
              class={[composerText, "min-h-11 py-3 text-base"]}
              {shell}
              style="caret-color: var(--text)"
              describedby={prediction ? "composer-prediction" : undefined}
              keyshortcuts={prediction ? "Tab ArrowRight" : undefined}
              bind:value={() => (submitted === editor ? "" : text), (value) => (text = value)}
              bind:composing
              {items}
              {skills}
              onselection={recordSelection}
              {onkeydown}
              onpaste={(event) => {
                if (disabled || shell) return;
                const files = event.clipboardData?.files?.length
                  ? Array.from(event.clipboardData.files)
                  : Array.from(event.clipboardData?.items ?? [])
                      .filter((item) => item.kind === "file")
                      .map((item) => item.getAsFile())
                      .filter((file): file is File => file !== null);
                if (!files.length) return;
                if (!event.clipboardData?.types.includes("text/plain")) event.preventDefault();
                tray?.add(files);
              }}
              {disabled}
              placeholder={shell
                ? `Shell command on ${machine.label}`
                : prediction
                  ? ""
                  : asking
                    ? "Answer the prompt above, or write a follow-up…"
                    : stoppable
                      ? "Steer the active turn…"
                      : `Message ${addressee}`}
            />
          </div>
          {#if prediction}
            <Button
              variant="quiet"
              icon="check"
              label={prediction}
              title="Insert suggestion as an editable draft"
              class="mt-1 mr-2"
              onclick={acceptPrediction}
            >
              {#if !touch}<kbd class={kbd} aria-hidden="true">Tab</kbd>{/if}
            </Button>
          {/if}
        </div>
        <div class="tools">
          <DropdownMenu.Root>
            <DropdownMenu.Trigger {disabled}>
              {#snippet child({ props })}
                <Button
                  variant="quiet"
                  shape="round"
                  size="lg"
                  label="Attach"
                  title="Attach and tools"
                  {...props}
                >
                  <Plus class="size-5 text-muted" aria-hidden="true" strokeWidth={1.8} />
                </Button>
              {/snippet}
            </DropdownMenu.Trigger>
            <DropdownMenu.Content
              side="top"
              sideOffset={10}
              collisionPadding={8}
              loop
              aria-label="Attach and tools"
              onCloseAutoFocus={(event) => {
                if (pathing || presetDialog || shell) event.preventDefault();
              }}
            >
              <MenuItem icon="attach" disabled={shell} onclick={() => tray?.pick()}
                >Attach files</MenuItem
              >
              {#if !acpStream}
                <MenuItem icon="folder" disabled={shell} onclick={() => (pathing = true)}
                  >Attach path on {machine.label}</MenuItem
                >
                {#if presetsAvailable || !shell}<DropdownMenu.Separator />{/if}
                {#if presetsAvailable}
                  <MenuItem
                    icon="presets"
                    onclick={() =>
                      (presetDialog = {
                        machine,
                        thread,
                        seed: activeItems.length || shell ? "" : text,
                      })}
                  >
                    Presets
                  </MenuItem>
                {/if}
                {#if !shell}
                  <MenuItem
                    icon="terminal"
                    disabled={!!activeItems.length}
                    onclick={() => void rewrite("!" + text)}
                  >
                    Shell on {machine.label}
                    <DropdownMenu.Shortcut>!</DropdownMenu.Shortcut>
                  </MenuItem>
                {/if}
              {/if}
            </DropdownMenu.Content>
          </DropdownMenu.Root>
          {#if shell}
            <Button
              variant="quiet"
              icon="close"
              label="Exit shell"
              tooltip
              {disabled}
              onclick={() => void rewrite(text.slice(1))}
            />
          {/if}
        </div>
        <div class="flex min-w-0 items-center gap-1 max-[350px]:gap-0">
          {#if role}
            <Tag color={stream.roleColor(role)} class="max-w-24 max-sm:hidden">
              <span class="truncate">{role}</span>
            </Tag>
          {/if}
          <ThreadSettings
            {disabled}
            {acpStream}
            shellTarget={shell ? machine.label : undefined}
            onerror={(message) => (settingsError = message)}
            onmodels={(models, loaded) => {
              threadModels = models;
              modelsLoaded = loaded;
            }}
          />
          <ContextRing
            agent={activeStream.roster.agents.find((a) => a.thread === thread) ??
              activeStream.byName.get("/root")}
          />
          {#if stoppable}
            <Button
              variant="danger"
              icon="stop"
              label="Interrupt turn"
              shape="round"
              size="lg"
              tooltip
              disabled={acpStream
                ? acpStream.connection !== "open"
                : semantic.connection !== "open"}
              onclick={() => void stop()}
            />
          {/if}
          {#if speech.available && !speech.phase}
            <Button
              variant="quiet"
              shape="round"
              size="lg"
              label="Dictate"
              title="Dictate ({dictationShortcut})"
              aria-keyshortcuts={dictationShortcut}
              tooltip
              onclick={() => speech.start()}
            >
              <Mic class="size-5" aria-hidden="true" />
            </Button>
          {/if}
          <Button
            type="submit"
            variant="primary"
            shape="round"
            label={shell ? "Run shell command" : stoppable ? "Steer turn" : "Send message"}
            size="lg"
            tooltip
            disabled={!canSend}
          >
            <ArrowUp class="size-5" aria-hidden="true" strokeWidth={2} />
          </Button>
        </div>
      </div>
    </InputGroup.Addon>
  </ComposerCard>
  {#if !settingsError && !unavailable && !notice && !error && !stoppable}
    <p
      class="mt-1.5 text-center text-small text-muted max-sm:hidden [@media(max-height:36rem)]:hidden"
    >
      Threads keep running on the execution machine when you close this page.
    </p>
  {/if}
  {#if settingsError}<Alert class="mt-2 wrap-anywhere">{settingsError}</Alert>{/if}
  {#if unavailable && unavailable !== machine.state.text}
    <p class="mt-1.5 px-1 text-small text-muted">{unavailable}</p>
  {/if}
  <p
    class="mt-1.5 px-1 text-small text-muted"
    class:sr-only={!notice || !!activeStream.retryNotice}
    role="status"
  >
    {activeStream.retryNotice ? "" : notice}
  </p>
</div>

{#if overwrite}
  {@const target = overwrite}
  <Dialog title="Replace current draft?" onclose={() => (overwrite = undefined)}>
    <p>Your current text and attachments will be replaced.</p>
    <div class="mt-4 flex justify-end gap-2">
      <Button variant="quiet" data-initial-focus onclick={() => (overwrite = undefined)}>
        Cancel
      </Button>
      <Button variant="danger" {disabled} onclick={() => restoreMessage(target.source, target.id)}>
        Replace draft
      </Button>
    </div>
  </Dialog>
{/if}

{#if rewindThread === thread}
  <Rewind {machine} {thread} busy={stoppable} onclose={() => (rewindThread = undefined)} />
{/if}

{#if presetOpen && presetDialog}
  {@const target = presetDialog}
  <ComposerPresets
    {machine}
    {thread}
    seed={target.seed}
    slots={presetSlots}
    loading={readingPresets}
    readError={presetError}
    {disabled}
    onclose={() => (presetDialog = undefined)}
    onsaved={(slot, preset) => presetSaved(target, slot, preset)}
    onrecall={(draft) => {
      presetDialog = undefined;
      items = [];
      skills = [];
      editor.skills = [];
      editor.restored = undefined;
      void rewrite(draft);
    }}
  />
{/if}

{#if archiveTarget?.thread === thread}
  <Dialog title="Archive thread?" onclose={() => (archiveTarget = undefined)}>
    <p class="mb-2 font-medium wrap-anywhere">{machine.label}</p>
    <p>
      {stoppable
        ? "This will stop the current turn and archive the thread."
        : "This will archive the current thread."}
    </p>
    {#if archiveTarget.error}<Alert class="mt-2">{archiveTarget.error}</Alert>{/if}
    <div class="mt-4 flex justify-end gap-2">
      <Button variant="quiet" data-initial-focus onclick={() => (archiveTarget = undefined)}>
        {archiveTarget.pending ? "Dismiss" : "Cancel"}
      </Button>
      <Button variant="danger" disabled={archiveTarget.pending} onclick={confirmArchive}>
        {archiveTarget.pending ? "Archiving…" : "Archive"}
      </Button>
    </div>
  </Dialog>
{/if}

{#if replacing}
  <Dialog title="Replace One-off?" onclose={() => (replacing = false)}>
    <p>Replace closes One-off, stops its running work and starts from a fresh snapshot of Main.</p>
    <div class="mt-4 flex justify-end gap-2">
      <Button variant="quiet" data-initial-focus onclick={() => (replacing = false)}>Cancel</Button>
      <Button
        variant="danger"
        onclick={() => {
          replacing = false;
          void send(false, undefined, true);
        }}
      >
        Replace
      </Button>
    </div>
  </Dialog>
{/if}

{#if persistentPicker?.thread === thread && persistentPicker?.machine === machine}
  {@const picker = persistentPicker}
  <Dialog
    title="Select a model for persistent mode"
    onclose={() => {
      if (!picker.pending) persistentPicker = undefined;
    }}
  >
    <RadioChoices
      rows
      label="Persistent model"
      options={picker.models.map((item) => item.id || item.model)}
      value={picker.selected}
      disabled={picker.pending}
      onchange={(selected) => {
        if (persistentPicker === picker)
          persistentPicker = { ...picker, selected, error: undefined };
      }}
    >
      {#snippet children(id)}
        {@const choice = picker.models.find((item) => (item.id || item.model) === id)}
        <span class="min-w-0 truncate" title={choice?.displayName || choice?.model || id}>
          {choice?.displayName || choice?.model || id}
        </span>
      {/snippet}
    </RadioChoices>
    {#if picker.error}<Alert class="mt-2">{picker.error}</Alert>{/if}
    <div class="mt-4 flex justify-end gap-2">
      <Button
        variant="quiet"
        data-initial-focus
        disabled={picker.pending}
        onclick={() => (persistentPicker = undefined)}
      >
        Cancel
      </Button>
      <Button
        variant="primary"
        disabled={picker.pending || !picker.selected}
        onclick={async () => {
          if (!picker.selected || picker.pending) return;
          persistentPicker = { ...picker, pending: true, error: undefined };
          const failure = await semantic.enablePersistentMode(picker.selected, {
            id: picker.thread,
            machine: picker.machine,
          });
          if (
            persistentPicker?.thread !== picker.thread ||
            persistentPicker?.machine !== picker.machine
          )
            return;
          if (failure) {
            persistentPicker = { ...picker, pending: false, error: failure };
          } else {
            persistentPicker = undefined;
            await tick();
            field?.focus();
          }
        }}
      >
        {picker.pending ? "Applying…" : "Enable"}
      </Button>
    </div>
  </Dialog>
{/if}

<style>
  .writing {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    width: 100%;
    align-items: center;
    column-gap: 4px;
    padding-block: 2px;
  }

  .draft {
    grid-column: 1 / -1;
  }

  .tools {
    display: flex;
    align-items: center;
  }
</style>
