<script lang="ts">
  import { tick, onDestroy, untrack } from "svelte";
  import {
    attachmentRanges,
    formatPathReference,
    hostPathAttachment,
    labelAttachment,
    type PendingAttachment,
  } from "./attachments";
  import type { AcpAvailableCommand } from "./acp-transport";
  import type DraftField from "./DraftField.svelte";
  import type { Machine } from "./hub.svelte";
  import Path from "./Path.svelte";
  import type {
    Model,
    SkillsListResponse,
    ThreadFileSearchResponse,
    ThreadPresetsListResponse,
  } from "./protocol";
  import { PERSISTENT_EFFORT, persistentModels } from "./persistent";
  import { GEMINI_WEB, type Session } from "./protocol";
  import { SLASH_COMMANDS, supportsCommand, type SelectedSkill } from "./semantic.svelte";
  import { newIdentity } from "./transport";

  let {
    machine,
    thread,
    workspace,
    disabled,
    field,
    effort,
    models,
    presetsAvailable = false,
    presetSlots,
    geminiDraft = false,
    session,
    acpMode = false,
    acpCommands,
    acpSearchFiles,
    onskill,
    text = $bindable(),
    items = $bindable(),
    skills = [],
    error = $bindable(),
    caret = $bindable(),
    fileRequest = $bindable(),
    wantsSkills = $bindable(false),
  }: {
    machine: Machine;
    thread?: string;
    workspace?: string;
    disabled: boolean;
    field?: ReturnType<typeof DraftField>;
    effort?: string;
    models?: Model[];
    presetsAvailable?: boolean;
    presetSlots?: ThreadPresetsListResponse["presets"];
    geminiDraft?: boolean;
    session?: Session;
    acpMode?: boolean;
    acpCommands?: readonly AcpAvailableCommand[];
    acpSearchFiles?: (query: string, signal: AbortSignal) => Promise<string[]>;
    onskill: (replacement: string, skill: SelectedSkill) => void;
    text: string;
    items: PendingAttachment[];
    skills?: readonly SelectedSkill[];
    error?: string;
    caret?: number;
    fileRequest?: AbortController;
    wantsSkills?: boolean;
  } = $props();
  const touch = matchMedia("(pointer: coarse)").matches;
  const searchThread = $derived(
    acpMode ? workspace : (thread ?? machine.sessions?.find((s) => s.workspace === workspace)?.id),
  );
  onDestroy(() => fileRequest?.abort());
  type CompletionChoice = {
    name: string;
    description: string;
    insert: string;
    start: number;
    end: number;
    path?: string;
    skill?: { name: string; path: string };
    preset?: string;
    display?: string;
  };

  let skillCatalog = $state.raw<
    { name: string; path: string; display: string; description: string }[]
  >([]);
  let skillRevision = $state(0);
  let menuDismissed = $state(false);
  let menuIndex = $state(0);
  let list = $state<HTMLDivElement>();
  $effect(() => {
    list?.children[menuIndex]?.scrollIntoView({ block: "nearest" });
  });

  let fileChoices = $state.raw<{
    thread: string;
    query: string;
    paths: string[];
    error?: string;
  }>();

  const completionTarget = $derived.by(() => {
    if (disabled || text.startsWith("!")) return;
    if (text.startsWith("/") && !/\s/.test(text) && text.indexOf("/", 1) < 0) {
      return { kind: "/" as const, query: text.slice(1).toLowerCase(), start: 0, end: text.length };
    }
    const at = Math.min(caret ?? text.length, text.length);
    const match = /(?:^|\s)([@$][^\s]*)$/.exec(text.slice(0, at));
    if (match) {
      const token = match[1];
      const kind = token.startsWith("@") ? "@" : "$";
      if (kind === "$" && acpMode) return;
      const query = token.slice(1);
      const start = at - token.length;
      const end = at + (text.slice(at).match(/^\S*/)?.[0].length ?? 0);
      if (attachmentRanges(text, items).some((range) => range.start < end && range.end > start))
        return;
      if (skills.some((skill) => skill.start < end && skill.start + skill.name.length + 1 > start))
        return;
      return {
        kind,
        query: kind === "@" ? query : query.toLowerCase(),
        start,
        end,
      };
    }
    return undefined;
  });

  $effect(() =>
    machine.onNotification(({ method }) => {
      if (method === "skills/changed") skillRevision++;
    }),
  );

  const showSkills = $derived(!acpMode && completionTarget?.kind === "$");
  $effect(() => {
    wantsSkills = showSkills;
  });
  $effect(() => {
    void skillRevision;
    skillCatalog = [];
    if (acpMode || !showSkills || machine.connection !== "open") return;
    const cwd = workspace;
    const params = cwd ? { cwds: [cwd] } : {};
    const catalogRequest = new AbortController();
    void machine
      .request<SkillsListResponse>("skills/list", params, { signal: catalogRequest.signal })
      .then((res) => {
        if (catalogRequest.signal.aborted) return;
        const seen = new Set<string>();
        const loaded: typeof skillCatalog = [];
        for (const bucket of res.data ?? []) {
          for (const skill of bucket.skills ?? []) {
            if (!skill.enabled || !skill.name || !skill.path || seen.has(skill.path)) continue;
            seen.add(skill.path);
            loaded.push({
              name: skill.name,
              path: skill.path,
              display: skill.interface?.displayName || `$${skill.name}`,
              description:
                skill.interface?.shortDescription ||
                skill.shortDescription ||
                skill.description ||
                "",
            });
          }
        }
        skillCatalog = loaded;
      })
      .catch(() => {});
    return () => catalogRequest.abort();
  });
  $effect(() => {
    const target = completionTarget;
    if (target?.kind !== "@" || (acpMode && !target.query) || !searchThread) {
      fileChoices = undefined;
      return;
    }
    if (acpMode) {
      const searchFn = untrack(() => acpSearchFiles);
      if (!searchFn) {
        fileChoices = undefined;
        return;
      }
      fileChoices = undefined;
      const { query } = target;
      const scope = searchThread;
      const request = new AbortController();
      const timer = setTimeout(() => {
        void searchFn(query, request.signal)
          .then((paths) => {
            if (!request.signal.aborted) fileChoices = { thread: scope, query, paths };
          })
          .catch(() => {
            if (!request.signal.aborted)
              fileChoices = {
                thread: scope,
                query,
                paths: [],
                error: "File search unavailable.",
              };
          });
      }, 120);
      return () => {
        clearTimeout(timer);
        request.abort();
      };
    }
    if (machine.connection !== "open") {
      fileChoices = undefined;
      return;
    }
    fileChoices = undefined;
    const { query } = target;
    const threadId = searchThread;
    const owner = machine;
    const request = new AbortController();
    const timer = setTimeout(() => {
      void owner
        .request<ThreadFileSearchResponse>(
          "thread/files/search",
          { threadId, query },
          { signal: request.signal },
        )
        .then(({ paths }) => {
          if (!request.signal.aborted) fileChoices = { thread: threadId, query, paths };
        })
        .catch(() => {
          if (!request.signal.aborted)
            fileChoices = { thread: threadId, query, paths: [], error: "File search unavailable." };
        });
    }, 120);
    return () => {
      clearTimeout(timer);
      request.abort();
    };
  });

  const menuMatches = $derived.by((): CompletionChoice[] => {
    const target = completionTarget;
    if (!target || menuDismissed) return [];
    if (target.kind === "@") {
      if (!acpMode && !searchThread && workspace && target.query)
        return [
          {
            ...target,
            name: target.query,
            path: target.query,
            description: "Attach path",
            insert: "",
          },
        ];
      if (!fileChoices || searchThread !== fileChoices.thread || target.query !== fileChoices.query)
        return [];
      return fileChoices.paths.map((path) => ({
        name: path,
        description: "",
        insert: "",
        start: target.start,
        end: target.end,
        path,
      }));
    }
    const pool: Omit<CompletionChoice, "start" | "end">[] =
      target.kind === "/"
        ? acpMode
          ? (acpCommands ?? []).map((cmd) => {
              const name = "/" + cmd.name.replace(/^\/+/, "");
              return {
                name,
                description: cmd.description || cmd.input?.hint || "",
                insert: name + (cmd.input ? " " : ""),
              };
            })
          : SLASH_COMMANDS.flatMap<Omit<CompletionChoice, "start" | "end">>((c) => {
              if (!supportsCommand(c.name, geminiDraft ? { modelProvider: GEMINI_WEB } : session))
                return [];
              if (c.name === "/persistent") {
                const active = effort === PERSISTENT_EFFORT;
                if (!active && models && !persistentModels(models).length) return [];
                return [
                  {
                    name: c.name,
                    description: active ? "Disable persistent mode" : c.description,
                    insert: c.name,
                  },
                ];
              }
              return [
                {
                  name: c.name,
                  description: c.description,
                  insert: c.name + ("argument" in c ? " " : ""),
                },
              ];
            })
        : acpMode
          ? []
          : skillCatalog.map((s) => ({
              name: "$" + s.name,
              display: s.display,
              description: s.description,
              insert: "$" + s.name + " ",
              skill: { name: s.name, path: s.path },
            }));
    const q = target.query;
    const matched = !q
      ? pool
      : [
          ...pool.filter((c) => c.name.slice(1).toLowerCase().startsWith(q)),
          ...pool.filter(
            (c) =>
              !c.name.slice(1).toLowerCase().startsWith(q) &&
              (c.name.slice(1).toLowerCase().includes(q) ||
                c.display?.toLowerCase().includes(q) ||
                c.description.toLowerCase().includes(q)),
          ),
        ];
    if (target.kind === "$" && presetsAvailable && presetSlots) {
      for (const [slot, preset] of Object.entries(presetSlots)) {
        if (!preset) continue;
        const label = preset.label.trim().split("\n", 1)[0];
        if (label && label.toLowerCase().includes(q)) {
          matched.push({
            name: label,
            description: `Preset ${slot}: ${preset.input.trim().split("\n", 1)[0]}`,
            insert: preset.input,
            preset: slot,
          });
        }
      }
    }
    return matched.map((c) => ({ ...c, start: target.start, end: target.end }));
  });

  $effect(() => {
    void completionTarget?.kind;
    void completionTarget?.query;
    menuDismissed = false;
    menuIndex = 0;
  });

  async function pickCompletion(choice: CompletionChoice) {
    if (disabled || (choice.preset !== undefined && !presetsAvailable)) return;
    const draft = text;
    const position = caret;
    const before = text.slice(0, choice.start);
    const after = text.slice(choice.end);
    let insert = choice.insert;
    if (choice.path) {
      if (acpMode) {
        insert = formatPathReference(choice.path) + (/^[ \t]/.test(after) ? "" : " ");
      } else {
        fileRequest?.abort();
        const pending = new AbortController();
        const target = { machine, thread, workspace, deferUnadmitted: !searchThread };
        fileRequest = pending;
        error = undefined;
        let item: PendingAttachment;
        try {
          item = await hostPathAttachment(target, choice.path, newIdentity(), pending.signal);
        } catch (failure) {
          if (!pending.signal.aborted)
            error = failure instanceof Error ? failure.message : "Could not check that path.";
          return;
        } finally {
          if (fileRequest === pending) fileRequest = undefined;
        }
        if (
          pending.signal.aborted ||
          target.machine !== machine ||
          target.thread !== thread ||
          target.workspace !== workspace ||
          draft !== text ||
          position !== caret
        )
          return;
        const placeholder = labelAttachment(item, before + after);
        insert = placeholder + (/^[ \t]/.test(after) ? "" : " ");
        items = [...items, { ...item, placeholder }];
      }
    }
    const replacement = before + insert + after;
    if (choice.skill) {
      onskill(replacement, { ...choice.skill, start: choice.start });
    }
    text = replacement;
    const nextCaret = choice.start + insert.length;
    caret = nextCaret;
    menuDismissed = true;
    void tick().then(() => {
      if (!field) return;
      field.focus();
      field.setSelectionRange(nextCaret, nextCaret);
    });
  }
  export function handleKey(event: KeyboardEvent) {
    if (fileRequest && event.key === "Escape") {
      fileRequest.abort();
      fileRequest = undefined;
    }
    if (event.key === "Escape" && completionTarget && !menuDismissed) {
      event.preventDefault();
      menuDismissed = true;
      return true;
    }
    if (menuMatches.length) {
      if (event.key === "ArrowDown") {
        event.preventDefault();
        menuIndex = (menuIndex + 1) % menuMatches.length;
        return true;
      }
      if (event.key === "ArrowUp") {
        event.preventDefault();
        menuIndex = (menuIndex - 1 + menuMatches.length) % menuMatches.length;
        return true;
      }
      if (event.key === "Tab") {
        event.preventDefault();
        void pickCompletion(menuMatches[menuIndex] ?? menuMatches[0]);
        return true;
      }
      if (event.key === "Enter" && !event.shiftKey && !touch) {
        const chosen = menuMatches[menuIndex] ?? menuMatches[0];
        if (
          chosen &&
          (completionTarget?.kind !== "/" || text.trim().toLowerCase() !== chosen.name)
        ) {
          event.preventDefault();
          void pickCompletion(chosen);
          return true;
        }
      }
    }
    return false;
  }
</script>

{#if !menuDismissed && completionTarget?.kind === "@" && !menuMatches.length}
  <div role="status" class="mb-1.5 rounded-card bg-raised px-3 py-2 text-small text-muted">
    {!workspace && (!thread || acpMode)
      ? "Choose a workspace"
      : !searchThread
        ? "Type a path to attach"
        : acpMode && !completionTarget.query
          ? "Type to search for files"
          : !fileChoices
            ? "Searching…"
            : (fileChoices.error ?? "No matching files")}
  </div>
{:else if menuMatches.length}
  <div
    bind:this={list}
    role="listbox"
    aria-label={completionTarget?.kind === "@"
      ? "Files"
      : completionTarget?.kind === "$"
        ? presetsAvailable
          ? "Skills and presets"
          : "Skills"
        : "Slash commands"}
    class="@container mb-1.5 min-w-0 max-h-56 overflow-y-auto rounded-card bg-raised p-1"
  >
    {#each menuMatches as cmd, i (cmd.preset !== undefined ? `preset:${cmd.preset}` : (cmd.skill?.path ?? cmd.name))}
      <button
        type="button"
        role="option"
        aria-selected={i === menuIndex}
        class={[
          "flex w-full min-w-0 flex-col gap-0.5 @sm:flex-row @sm:items-baseline @sm:gap-3 rounded-control px-2.5 py-1.5 text-left text-small",
          i === menuIndex ? "bg-active text-ink" : "text-ink hover:bg-hover",
        ]}
        onmousedown={(e) => {
          e.preventDefault();
        }}
        onclick={() => pickCompletion(cmd)}
      >
        <span
          class={[
            "min-w-0 max-w-full font-mono font-medium wrap-anywhere",
            cmd.description && "@sm:w-2/5 @sm:shrink-0",
          ]}
        >
          {#if cmd.path}<Path path={cmd.path} />{:else}{cmd.display ?? cmd.name}{/if}
        </span>
        {#if cmd.description}
          <span class="min-w-0 max-w-full truncate text-muted @sm:flex-1" title={cmd.description}>
            {cmd.description}
          </span>
        {/if}
      </button>
    {/each}
  </div>
{/if}
