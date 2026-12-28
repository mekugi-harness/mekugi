<script lang="ts">
  import Ellipsis from "@lucide/svelte/icons/ellipsis";
  import EllipsisVertical from "@lucide/svelte/icons/ellipsis-vertical";
  import Archive from "@lucide/svelte/icons/archive";
  import Pin from "@lucide/svelte/icons/pin";
  import PinOff from "@lucide/svelte/icons/pin-off";
  import Trash2 from "@lucide/svelte/icons/trash-2";
  import X from "@lucide/svelte/icons/x";
  import GitFork from "@lucide/svelte/icons/git-fork";
  import Pencil from "@lucide/svelte/icons/pencil";
  import { onDestroy } from "svelte";
  import { acp, type AcpThreadActions } from "./acp.svelte";
  import { hub, type Machine } from "./hub.svelte";
  import { keycaps, shortcuts } from "./shortcuts.svelte";
  import { semantic } from "./semantic.svelte";
  import { threadUndoKey, undo } from "./undo.svelte";
  import { compose, select, selectAcp, view } from "./view.svelte";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import Dialog from "./ui/Dialog.svelte";
  import Field from "./ui/Field.svelte";
  import * as Popover from "./ui/popover";
  import { input as inputStyle } from "./ui/styles";
  import * as DropdownMenu from "./ui/dropdown-menu";

  let {
    placement,
    machine,
    id,
    title,
    agent,
    available = true,
    onfork,
    onerror,
    remotePinned,
    side = false,
    disabled = false,
    archiveDisabled = false,
    onarchive,
  }: {
    placement: "title" | "sidebar" | "workbench";
    machine: Machine;
    id: string;
    title: string;
    agent?: AcpThreadActions;
    available?: boolean;
    onfork?: () => void;
    onerror: (error?: string) => void;
    remotePinned?: boolean;
    side?: boolean;
    disabled?: boolean;
    archiveDisabled?: boolean;
    onarchive?: () => void;
  } = $props();

  const kind = $derived(agent?.agentKind);
  const stateId = $derived(agent?.stateId ?? id);
  const pinned = $derived(hub.isPinned(machine.id, stateId, remotePinned));
  function pin() {
    onerror();
    void hub.togglePin(machine.id, stateId, remotePinned);
  }
  let archiveItem = $state<HTMLDivElement | null>(null);
  function menuKeydown(event: KeyboardEvent) {
    if (event.defaultPrevented || shortcuts.match(event) !== "Archive thread") return;
    // Keep the window shortcut from archiving a different, active thread.
    event.preventDefault();
    if (!event.repeat && !archiveDisabled) archiveItem?.click();
  }
  function archive() {
    onerror();
    if (onarchive) return onarchive();
    const owner = machine;
    const targetId = id;
    const targetStateId = stateId;
    const isAcp = !!agent;
    undo.schedule({
      targetKey: threadUndoKey(owner.id, targetStateId),
      label: "Thread archived",
      title,
      machine: owner.label,
      icon: "archive",
      commit: () =>
        isAcp ? hub.archiveAcpThread(owner.id, targetStateId) : hub.archiveThread(owner, targetId),
    });
  }
  function remove() {
    onerror();
    const owner = machine;
    const targetId = agent?.threadId ?? id;
    const targetAgentId = agent?.agentId;
    const targetStateId = stateId;
    const targetTitle = title;
    const closeOnly = kind === "agy" || kind === "acp";
    const isActive =
      view.machine === owner.id &&
      (targetAgentId
        ? view.acpAgent === targetAgentId && view.acpSession === targetId
        : view.session === targetId);
    const previousHash = isActive ? location.hash : undefined;
    let navigatedHash: string | undefined;
    undo.schedule({
      targetKey: threadUndoKey(owner.id, targetStateId),
      label: closeOnly ? "Thread closed" : "Thread deleted",
      title: targetTitle,
      machine: owner.label,
      icon: closeOnly ? "close" : "delete",
      commit: async () => {
        if (targetAgentId) {
          const state = acp.forMachine(owner.id);
          return state ? state.closeSession(targetAgentId, targetId) : "Machine disconnected.";
        }
        return hub.deleteThread(owner, targetId);
      },
      onundo: () => {
        if (previousHash !== undefined && location.hash === navigatedHash) {
          location.hash = previousHash;
        }
      },
    });
    if (isActive) {
      compose(owner.id, hub.allMachines || undefined, undefined, false);
      navigatedHash = location.hash;
    }
  }
  let renameOpen = $state(false);
  let renameValue = $state("");
  let savingName = $state(false);
  let suggestingTitle = $state(false);
  let renameError = $state<string>();
  let forking = $state(false);
  let disposed = false;
  onDestroy(() => {
    disposed = true;
  });

  async function forkThread() {
    if (forking) return;
    const source = location.href;
    forking = true;
    onerror();
    const res = agent ? await agent.fork() : await semantic.fork({ machine, id });
    forking = false;
    if (disposed || location.href !== source) return;
    if ("error" in res) return onerror(res.error);
    if (agent) selectAcp(machine.id, agent.agentId, res.id);
    else select(machine.id, res.id);
    onfork?.();
  }

  async function saveRename() {
    const trimmed = renameValue.trim();
    if (!trimmed || savingName) return;
    savingName = true;
    renameError = undefined;
    const err = agent
      ? await agent.rename(trimmed)
      : await semantic.rename({ machine, id }, trimmed);
    savingName = false;
    if (err) {
      renameError = err;
      return;
    }
    renameOpen = false;
  }

  async function requestSuggestedTitle() {
    if (suggestingTitle || savingName) return;
    suggestingTitle = true;
    renameError = undefined;
    const result = await semantic.suggestTitle({ machine, id });
    suggestingTitle = false;
    if (result.error) {
      renameError = result.error;
      return;
    }
    if (result.title) {
      renameValue = result.title;
    }
  }
</script>

<DropdownMenu.Root>
  <DropdownMenu.Trigger>
    {#snippet child({ props })}
      {#if placement === "title"}
        <Button variant="quiet" shape="icon" label="Thread actions" {...props}>
          <Ellipsis size={16} strokeWidth={1.75} aria-hidden="true" />
        </Button>
      {:else}
        <button
          type="button"
          {...props}
          class={[
            "inline-flex items-center justify-center text-muted transition-colors hover:bg-active hover:text-ink hover:opacity-100 group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100 aria-expanded:bg-active aria-expanded:text-ink aria-expanded:opacity-100",
            placement === "sidebar"
              ? "thread-menu-trigger size-5 rounded-sm opacity-72"
              : "size-8 rounded-control opacity-70 max-sm:size-11 pointer-coarse:size-11",
          ]}
          aria-label="Thread actions for {title}"
          title="More actions"
        >
          <EllipsisVertical
            size={placement === "sidebar" ? "0.875rem" : "0.9375rem"}
            strokeWidth={1.75}
            aria-hidden="true"
          />
        </button>
      {/if}
    {/snippet}
  </DropdownMenu.Trigger>
  <DropdownMenu.Content
    align="end"
    sideOffset={6}
    collisionPadding={8}
    loop
    aria-label="Thread actions"
    onkeydown={menuKeydown}
  >
    <DropdownMenu.Item onSelect={pin}>
      {#if pinned}
        <PinOff aria-hidden="true" /> Unpin
      {:else}
        <Pin aria-hidden="true" /> Pin
      {/if}
    </DropdownMenu.Item>
    {#if available}
      {#if !agent || agent.canRename}
        <DropdownMenu.Item
          {disabled}
          onSelect={() => {
            renameValue = title;
            renameError = undefined;
            renameOpen = true;
          }}
        >
          <Pencil aria-hidden="true" /> Rename
        </DropdownMenu.Item>
      {/if}
      {#if !agent || agent.canFork}
        <DropdownMenu.Item disabled={disabled || forking} onSelect={() => void forkThread()}>
          <GitFork aria-hidden="true" />
          {forking ? "Forking…" : "Fork"}
        </DropdownMenu.Item>
      {/if}

      <DropdownMenu.Item
        bind:ref={archiveItem}
        aria-keyshortcuts={shortcuts.keys("Archive thread")}
        disabled={archiveDisabled}
        onSelect={() => void archive()}
      >
        <Archive aria-hidden="true" /> Archive
        <DropdownMenu.Shortcut aria-hidden="true"
          >{keycaps(shortcuts.bindings["Archive thread"]).join("+")}</DropdownMenu.Shortcut
        >
      </DropdownMenu.Item>
      {#if !side && (!agent || agent.canClose)}
        <DropdownMenu.Separator />
        {#if kind === "agy" || kind === "acp"}
          <DropdownMenu.Item {disabled} onSelect={remove}>
            <X aria-hidden="true" /> Close
          </DropdownMenu.Item>
        {:else}
          <DropdownMenu.Item variant="destructive" {disabled} onSelect={remove}>
            <Trash2 aria-hidden="true" /> Delete
          </DropdownMenu.Item>
        {/if}
      {/if}
    {/if}
  </DropdownMenu.Content>
</DropdownMenu.Root>

{#if renameOpen}
  <Dialog title="Rename thread on {machine.label}" onclose={() => (renameOpen = false)}>
    <form
      onsubmit={(event) => {
        event.preventDefault();
        void saveRename();
      }}
    >
      <Field label="Thread name">
        <input class={inputStyle} bind:value={renameValue} required autocomplete="off" />
      </Field>
      {#if renameError}<Alert class="mt-2">{renameError}</Alert>{/if}
      <div class="mt-4 flex items-center justify-between gap-2">
        {#if !agent}<Button
            variant="quiet"
            icon="thought"
            disabled={savingName || suggestingTitle}
            onclick={() => void requestSuggestedTitle()}
          >
            {suggestingTitle ? "Suggesting…" : "Suggest title"}
          </Button>
        {:else if agent.localRename}
          <Popover.Root>
            <Popover.Trigger openOnHover openDelay={150}>
              {#snippet child({ props })}
                <Button variant="quiet" icon="info" label="Where is the name saved?" {...props} />
              {/snippet}
            </Popover.Trigger>
            <Popover.Content align="start" side="top" collisionPadding={8}>
              This name is saved in Mekugi only. It won’t change in {agent.agentLabel}.
            </Popover.Content>
          </Popover.Root>
        {/if}
        <div class="ml-auto flex justify-end gap-2">
          <Button variant="quiet" onclick={() => (renameOpen = false)}>Cancel</Button>
          <Button
            type="submit"
            variant="primary"
            disabled={savingName || suggestingTitle || !renameValue.trim()}
          >
            {savingName ? "Saving…" : "Save"}
          </Button>
        </div>
      </div>
    </form>
  </Dialog>
{/if}

<style>
  @media (hover: none), (width < 40rem) {
    .thread-menu-trigger {
      min-width: 44px;
      min-height: 44px;
      position: relative;
    }
    .thread-menu-trigger :global(svg) {
      position: absolute;
      right: var(--inset);
      top: calc(var(--metadata-center) - 0.4375rem);
    }
  }
</style>
