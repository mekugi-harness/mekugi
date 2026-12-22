<script lang="ts">
  import PromptBubble from "./PromptBubble.svelte";
  import CompletionMenu from "./CompletionMenu.svelte";
  import { skillsAfterEdit } from "./semantic.svelte";
  import Alert from "./ui/Alert.svelte";
  import { onDestroy, untrack } from "svelte";
  import Attachments from "./Attachments.svelte";
  import {
    activeAttachments,
    prepareAttachments,
    resolveDeferredPathAttachments,
    submissionAttachments,
    uploadBytes,
    uploadLimit,
    type InitialInput,
    type PendingAttachment,
  } from "./attachments";
  import DraftField from "./DraftField.svelte";
  import { basename } from "./format";
  import { hub, type Machine } from "./hub.svelte";
  import { parseWorktree } from "./listings";
  import ModelControl from "./ModelControl.svelte";
  import type { Model, ProfileSummary, Start, ThreadPresetsListResponse } from "./protocol";
  import Button from "./ui/Button.svelte";
  import ComposerCard from "./ui/ComposerCard.svelte";
  import * as InputGroup from "./ui/input-group";
  import Menu from "./ui/Menu.svelte";
  import MenuItem from "./ui/MenuItem.svelte";
  import Picker from "./ui/Picker.svelte";
  import { chip, composerText, composerTools } from "./ui/styles";
  import { compose, select, view } from "./view.svelte";

  // A new thread starts from its first message. The toolbar picks where it
  // runs and with which model.
  let {
    machine,
    onopened,
  }: {
    machine: Machine;
    onopened: (machine: string, initial: InitialInput) => void;
  } = $props();
  // App keys NewThread by machine. Only the latest catalog may enable submission.
  let profiles = $state.raw<ProfileSummary[]>();
  let models = $state.raw<Model[]>();
  let loadError = $state<string>();
  let modelController = $state.raw<AbortController>();
  const workspaces = $derived.by(() => {
    const paths = new Set<string>();
    for (const session of machine.sessions ?? []) {
      if (session.workspace && !parseWorktree(session.workspace)) paths.add(session.workspace);
      if (paths.size === 20) break;
    }
    return [...paths];
  });
  const owner = untrack(() => machine);
  const savedDraft = owner.draft;
  let selectedWorkspace = $state(savedDraft.workspace ?? untrack(() => view.workspace));
  const workspace = $derived(selectedWorkspace ?? workspaces[0] ?? "");
  const workspaceAdmitted = $derived(workspaces.includes(workspace));
  let profile = $state(savedDraft.profile ?? "");
  let model = $state(savedDraft.model ?? "");
  let effort = $state(savedDraft.effort ?? "");
  let text = $state(savedDraft.text);
  let menu = $state<ReturnType<typeof CompletionMenu>>();
  let field = $state<ReturnType<typeof DraftField>>();
  let caret = $state<number>();
  let fileRequest = $state<AbortController>();
  let wantsSkills = $state(false);
  let presetSlots = $state.raw<ThreadPresetsListResponse["presets"]>();
  let presetError = $state<string>();
  let skillText = savedDraft.text;
  let skills = savedDraft.skills ?? [];
  $effect(() => {
    skills = skillsAfterEdit(skillText, text, skills);
    skillText = text;
  });
  const shell = $derived(text.startsWith("!"));
  const emptyShell = $derived(shell && !text.slice(1).trim());
  let items = $state<PendingAttachment[]>(savedDraft.items);
  let pathing = $state(false);
  let error = $state<string>();
  let progress = $state("");
  let controller = $state<AbortController>();
  let tray = $state<ReturnType<typeof Attachments>>();
  let disposed = false;
  let opened = false;
  const touch = matchMedia("(pointer: coarse)").matches;
  const modelId = (m: Model) => m.id || m.model;
  const connected = $derived(machine.connection === "open");
  const busy = $derived(!!controller);
  const sendingMessage = $derived(busy && !shell && !text.startsWith("/"));
  const activeItems = $derived(activeAttachments(text, items));
  onDestroy(() => {
    disposed = true;
    owner.draft =
      opened || (!text && !items.length)
        ? { text: "", items: [] }
        : {
            text,
            skills,
            items,
            workspace: workspace || undefined,
            profile: profiles ? profile : savedDraft.profile,
            model,
            effort,
          };
    modelController?.abort();
    controller?.abort();
  });

  $effect(() => {
    presetSlots = undefined;
    presetError = undefined;
    if (!wantsSkills || !connected) return;
    const request = new AbortController();
    void machine
      .request<ThreadPresetsListResponse>(
        "thread/presets/list",
        workspace ? { cwd: workspace } : {},
        { signal: request.signal },
      )
      .then(({ presets }) => {
        if (!request.signal.aborted) presetSlots = presets;
      })
      .catch(() => {
        if (!request.signal.aborted) presetError = "Could not read presets.";
      });
    return () => request.abort();
  });

  // A new listing must not move an in-progress draft to another workspace.
  $effect(() => {
    if (selectedWorkspace === undefined && workspaces[0]) selectedWorkspace = workspaces[0];
    if (owner.connection === "open" && !profiles && !modelController && !loadError)
      untrack(() => load());
  });
  function profileChoices(list: ProfileSummary[]) {
    const counts = new Map<string, number>();
    for (const item of list) {
      counts.set(item.providerId, (counts.get(item.providerId) ?? 0) + 1);
    }
    return list.map((item) => {
      const duplicate = (counts.get(item.providerId) ?? 0) > 1;
      return {
        value: item.id ?? "",
        label: duplicate && item.id ? `${item.providerId} (${item.id})` : item.providerId,
        detail: item.baseUrl ?? undefined,
      };
    });
  }

  async function load(next?: string) {
    modelController?.abort();
    const pending = new AbortController();
    modelController = pending;
    loadError = undefined;
    error = undefined;
    if (!profiles) {
      const result = await hub.startProfiles(owner, savedDraft.profile, pending.signal);
      if (pending.signal.aborted) return;
      if ("error" in result) {
        loadError = result.error;
        modelController = undefined;
        return;
      }
      profiles = result.profiles;
      next = result.profile;
    }
    if (next !== undefined && next !== profile) {
      profile = next;
      model = "";
      effort = "";
    }
    const result = await hub.startModels(owner, profile, pending.signal);
    if (pending.signal.aborted) return;
    modelController = undefined;
    if ("error" in result) {
      models = undefined;
      loadError = result.error;
      return;
    }
    models = result.models;
    if (model && models.some((candidate) => modelId(candidate) === model)) return;
    model = result.defaultModel;
    effort = "";
  }

  async function start() {
    if (
      controller ||
      modelController ||
      !models ||
      fileRequest ||
      !connected ||
      !workspace.trim() ||
      tray?.checkingPath() ||
      emptyShell
    )
      return;
    const pending = new AbortController();
    controller = pending;
    error = undefined;
    const target = machine;
    try {
      if (!text.trim() && !activeItems.length)
        throw new Error("Write a first message or attach something.");
      const submitted = submissionAttachments(text, items);
      const hasDeferred = submitted.some((item) => "path" in item && item.deferred);
      const request: Start = {
        workspace,
        profile: profile || undefined,
        model,
        effort: effort || undefined,
      };
      const openStarted = (
        started: InitialInput["started"],
        draft: Omit<InitialInput, "started">,
      ) => {
        onopened(target.id, {
          started,
          ...draft,
          skills: skillsAfterEdit(skillText, draft.text, skills),
        });
        opened = true;
        select(target.id, started.thread.id);
      };
      const draftFailureMessage = (failure: unknown, fallback: string) =>
        pending.signal.aborted
          ? "Cancelled. Edit or resend your draft in the new thread."
          : failure instanceof Error
            ? failure.message
            : fallback;
      const updateReadProgress = (read: number, total: number) => {
        progress = total
          ? `Reading attachments: ${Math.round((read / total) * 100)}%`
          : "Preparing input…";
      };
      if (hasDeferred) {
        if (uploadBytes(submitted) > uploadLimit)
          throw new Error("Uploads exceed the 32 MiB limit. Remove files and try again.");
        let draftText = text;
        let draftItems = [...submitted];
        pending.signal.throwIfAborted();
        progress = "Starting the thread…";
        const result = await hub.createSession(request, target, pending.signal);
        if (disposed) return;
        if ("error" in result) {
          error = result.error;
          return;
        }
        let failureFallback = "Could not check attachments.";
        try {
          progress = "Checking attachments…";
          const resolved = await resolveDeferredPathAttachments(
            { machine: target, thread: result.response.thread.id },
            draftText,
            draftItems,
            pending.signal,
          );
          if (disposed) return;
          draftText = resolved.text;
          draftItems = resolved.items;
          if (!resolved.ok) {
            openStarted(result.response, {
              text: draftText,
              items: draftItems,
              attachments: [],
              draftError: resolved.error,
            });
            return;
          }
          failureFallback = "Could not prepare attachments.";
          const attachments = await prepareAttachments(
            submissionAttachments(draftText, draftItems),
            pending.signal,
            updateReadProgress,
          );
          if (disposed) return;
          openStarted(result.response, { text: draftText, items: draftItems, attachments });
        } catch (failure) {
          if (disposed) return;
          openStarted(result.response, {
            text: draftText,
            items: draftItems,
            attachments: [],
            draftError: draftFailureMessage(failure, failureFallback),
          });
        }
        return;
      }
      const attachments = await prepareAttachments(submitted, pending.signal, updateReadProgress);
      const draft = { text, items: [...items], attachments };
      pending.signal.throwIfAborted();
      progress = "Starting the thread…";
      const result = await hub.createSession(request, target, pending.signal);
      if (disposed) return;
      if ("error" in result) {
        error = result.error;
        return;
      }
      openStarted(result.response, draft);
    } catch (failure) {
      if (!disposed)
        error = pending.signal.aborted
          ? "Cancelled. Work the machine already admitted may continue."
          : failure instanceof Error
            ? failure.message
            : "Could not prepare attachments.";
    } finally {
      controller = undefined;
      progress = "";
    }
  }
  function onkeydown(event: KeyboardEvent) {
    if (event.isComposing || event.keyCode === 229 || menu?.handleKey(event)) return;
    if (event.key === "Enter" && !event.shiftKey && !touch) {
      event.preventDefault();
      void start();
    }
  }
  const ready = $derived(
    connected &&
      !busy &&
      !modelController &&
      !fileRequest &&
      !tray?.checkingPath() &&
      !!models &&
      !!workspace.trim() &&
      !emptyShell &&
      (!!text.trim() || !!activeItems.length),
  );
</script>

<section
  class="grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)] content-center overflow-y-auto py-4 pb-[9dvh] max-sm:grid-rows-[1fr_auto] max-sm:content-stretch max-sm:pb-safe-2"
  aria-labelledby="new-heading"
>
  <div class="mx-auto w-full max-w-column px-6 max-sm:contents">
    <div
      class="mb-7 grid justify-items-center gap-2 text-center max-sm:mb-0 max-sm:max-w-80 max-sm:place-self-center max-sm:py-6"
    >
      <img src="/icon-64.png" alt="" class="mb-1 size-9 rounded-card" />
      <h1
        id="new-heading"
        class="text-[2.38rem] leading-[1.16] font-[515] tracking-[-0.053em] text-ink focus:outline-none max-sm:text-[1.95rem]"
        tabindex="-1"
      >
        What should main work on?
      </h1>
    </div>
    <div class="min-w-0 max-sm:px-4">
      <div class="mb-1 flex min-w-0 items-center justify-between gap-2 text-muted">
        <Picker
          class="min-w-0 shrink"
          label="Machine"
          title="Execution machine"
          icon="monitor"
          value={machine.id}
          groups={[
            {
              choices: hub.machines.map((candidate) => ({
                value: candidate.id,
                label: candidate.label,
                detail: candidate.endpoint,
                disabled: candidate.connection !== "open",
                tone: candidate.state.tone || "idle",
              })),
            },
          ]}
          disabled={busy}
          confirmed
          onchange={compose}
        />
        {#if models}
          <!-- A path shows its folder name; the list and title show it whole. -->
          <Picker
            class="min-w-0 shrink"
            label="Workspace on {machine.label}"
            title={workspace}
            icon="folder"
            entry="Workspace path"
            path
            text={basename(workspace) || "Choose a workspace"}
            bind:value={() => workspace, (path) => (selectedWorkspace = path)}
            groups={[
              {
                choices: workspaces.map((path) => ({
                  value: path,
                  label: basename(path),
                  detail: path,
                })),
              },
            ]}
            disabled={busy}
          />
        {/if}
      </div>
      {#if sendingMessage}
        <div class="mb-4 ml-auto max-h-[40dvh] max-w-[85%] overflow-auto">
          <PromptBubble entry={{ text: text || "Attachments", seq: 0, position: 0 }} />
        </div>
      {/if}
      <CompletionMenu
        bind:this={menu}
        {machine}
        {field}
        bind:text
        bind:items
        bind:caret
        bind:fileRequest
        bind:error
        bind:wantsSkills
        presetsAvailable
        {presetSlots}
        {workspace}
        {models}
        {effort}
        disabled={busy || !connected}
        onskill={(replacement, skill) => {
          skills = [...skillsAfterEdit(skillText, replacement, skills), skill];
          skillText = replacement;
        }}
      />
      <ComposerCard
        {shell}
        accepts={!busy && !shell}
        onfiles={(files) => tray?.add(files)}
        onsubmit={() => void start()}
      >
        <Attachments
          bind:this={tray}
          bind:items
          bind:text
          bind:pathing
          machine={machine.label}
          previewTarget={{ machine, workspace, deferUnadmitted: !workspaceAdmitted }}
          disabled={busy || shell}
        />
        <div class="relative min-w-0">
          <DraftField
            id="new-text"
            bind:this={field}
            onselection={(start) => (caret = start)}
            {shell}
            label={shell ? "Shell command" : "First message"}
            class={[composerText, "min-h-[3.65rem] pt-3.5 pb-1.5 text-base"]}
            bind:value={() => (sendingMessage ? "" : text), (value) => (text = value)}
            {items}
            {onkeydown}
            onpaste={(event) => {
              const files = event.clipboardData?.files;
              if (!files?.length || busy || shell) return;
              if (!event.clipboardData?.types.includes("text/plain")) event.preventDefault();
              tray?.add(files);
            }}
            disabled={busy}
            placeholder={shell ? `Shell command on ${machine.label}` : "Message main…"}
          />
        </div>
        <InputGroup.Addon
          align="block-end"
          class="{composerTools} cursor-default flex-wrap gap-1 text-body font-normal select-auto"
        >
          {#if shell}
            <Button
              variant="quiet"
              icon="close"
              label="Exit shell"
              tooltip
              disabled={busy}
              onclick={() => (text = text.slice(1))}>Shell</Button
            >
          {:else}
            <Menu label="More ways to start" icon="plus" disabled={busy}>
              {#snippet children(close)}
                <MenuItem
                  icon="attach"
                  onclick={() => {
                    close();
                    tray?.pick();
                  }}>Attach files</MenuItem
                >
                <MenuItem
                  icon="folder"
                  onclick={() => {
                    close();
                    pathing = true;
                  }}>Attach path on {machine.label}</MenuItem
                >
              {/snippet}
            </Menu>
          {/if}
          {#if profiles?.length || models}
            <div class="flex min-w-0 flex-1 items-center justify-end gap-1">
              {#if profiles?.length}
                <Picker
                  class="min-w-0 shrink text-body"
                  label="Profile"
                  title="Model profile"
                  value={profile}
                  groups={[{ choices: profileChoices(profiles) }]}
                  disabled={busy}
                  confirmed
                  onchange={(next) => void load(next)}
                />
              {/if}
              {#if models}
                <ModelControl
                  {models}
                  {model}
                  {effort}
                  automatic
                  disabled={busy || !!modelController}
                  onmodel={(value) => {
                    model = value;
                    effort = "";
                  }}
                  oneffort={(value) => (effort = value)}
                />
              {/if}
            </div>
          {:else if connected && !loadError}
            <span class="{chip} border-dashed" role="status">Loading workspaces and models…</span>
          {/if}
          {#if !models}<span class="flex-1 max-sm:hidden"></span>{/if}
          {#if busy}<Button variant="quiet" onclick={() => controller?.abort()}>Cancel</Button>{/if}
          <Button
            type="submit"
            variant="primary"
            shape="round"
            icon="send"
            label={shell ? "Start thread and run shell command" : "Start thread"}
            size="lg"
            disabled={!ready}
          />
        </InputGroup.Addon>
      </ComposerCard>
      <div class="px-1 text-small has-[>*]:pt-2.5" aria-live="polite">
        {#if error || presetError}<Alert>{error ?? presetError}</Alert>
        {:else if progress}<p class="text-muted">{progress}</p>
        {:else if !connected}<p
            class={machine.state.tone === "alert" ? "text-negative" : "text-muted"}
          >
            {machine.label}: {machine.state.text}. {machine.error ?? ""}
          </p>
        {:else if loadError}<p class="text-negative">
            {loadError}
            <button type="button" class="underline" onclick={() => load()}>Retry</button>
          </p>{/if}
      </div>
    </div>
  </div>
</section>
