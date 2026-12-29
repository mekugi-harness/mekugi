<script lang="ts">
  import { shortcuts } from "./shortcuts.svelte";
  import { onDestroy, untrack } from "svelte";
  import AgyMark from "./AgyMark.svelte";
  import { acp, selectBestGeminiAccount, type AcpGeminiAccountInfo } from "./acp.svelte";
  import { prepareAcpDraft } from "./acp-attachments";
  import { acpCatalogToModels } from "./acp-catalog";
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
  import CompletionMenu from "./CompletionMenu.svelte";
  import CodeXml from "@lucide/svelte/icons/code-xml";
  import Mic from "@lucide/svelte/icons/mic";
  import { Dictation } from "./dictation.svelte";
  import ComposerError from "./ComposerError.svelte";
  import DraftField from "./DraftField.svelte";
  import { basename } from "./format";
  import { hub, type Machine } from "./hub.svelte";
  import { parseWorktree } from "./listings";
  import Mark from "./Mark.svelte";
  import ModelControl, { type ModelProviderGroup } from "./ModelControl.svelte";
  import PromptBubble from "./PromptBubble.svelte";
  import type {
    Model,
    ModelListResponse,
    ProfileSummary,
    Start,
    ThreadPresetsListResponse,
    ThreadReadResponse,
  } from "./protocol";
  import { skillsAfterEdit, type SelectedSkill } from "./semantic.svelte";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import ComposerCard from "./ui/ComposerCard.svelte";
  import * as InputGroup from "./ui/input-group";
  import Menu from "./ui/Menu.svelte";
  import MenuItem from "./ui/MenuItem.svelte";
  import Picker, { type ChoiceGroup } from "./ui/Picker.svelte";
  import { chip, composerText, composerTools } from "./ui/styles";
  import {
    compose,
    composeAcp,
    select,
    view,
    consumeMessage,
    consumeNewThreadConfig,
  } from "./view.svelte";

  // A new thread starts from its first message. The toolbar picks where it
  // runs and with which model.
  let {
    machine,
    onopened,
  }: {
    machine: Machine;
    onopened: (machine: string, initial: InitialInput) => void;
  } = $props();
  // App keys NewThread by machine. Seed from the machine's cached catalog for
  // instant revisit/profile switching, then revalidate in the background.
  const owner = untrack(() => machine);
  const savedDraft = owner.draft;
  const cachedProfiles = owner.cachedProfiles;
  const initialProfile = cachedProfiles
    ? hub.selectProfile(cachedProfiles, savedDraft.profile)
    : (savedDraft.profile ?? "");
  const cachedModels = owner.cachedModels.get(initialProfile);
  let profiles = $state.raw<ProfileSummary[] | undefined>(cachedProfiles);
  let models = $state.raw<Model[] | undefined>(cachedModels?.models);
  let loadError = $state<string>();
  let modelController = $state.raw<AbortController>();
  let loadingCatalog = $state(!cachedModels);
  let catalogLoaded = false;
  const acpState = $derived(acp.forMachine(machine.id));
  const acpAgents = $derived(acpState?.selectableAgents ?? []);

  let selectedBackend = $state<string>(
    untrack(() => (view.newAcp && view.acpAgent ? view.acpAgent : "mekugi")),
  );
  $effect(() => {
    if (view.newAcp && view.acpAgent) {
      selectedBackend = view.acpAgent;
    } else if (view.newThread && untrack(() => selectedBackend) !== "gemini-web") {
      selectedBackend = "mekugi";
    }
  });
  const isNativeGeminiWeb = $derived(selectedBackend === "gemini-web");
  const activeAcpAgent = $derived(
    selectedBackend !== "mekugi" && selectedBackend !== "gemini-web"
      ? acpAgents.find((agent) => agent.id === selectedBackend)
      : undefined,
  );
  const acpHints = $derived(
    activeAcpAgent ? acpState?.agentConfigHints.get(activeAcpAgent.id) : undefined,
  );
  let acpMode = $state("");
  let acpConfigs = $state<Record<string, string>>({});
  let geminiContext = $state(true);
  let selectedGeminiAccount = $state<string>("");
  const probedGeminiAgents = new Set<string>();
  const isGeminiWeb = $derived(activeAcpAgent?.kind === "gemini");

  $effect(() => {
    const state = acpState;
    if (!state || state.connection !== "open") return;
    if (activeAcpAgent?.kind === "gemini" && activeAcpAgent.ready) {
      const key = `${machine.id}:${activeAcpAgent.id}`;
      if (!probedGeminiAgents.has(key)) {
        probedGeminiAgents.add(key);
        void state.refreshAgentAuthStatus(activeAcpAgent.id);
      }
    }
  });

  const geminiAuthDetails = $derived(
    activeAcpAgent?.kind === "gemini"
      ? acpState?.agentAuthDetails.get(activeAcpAgent.id)
      : undefined,
  );
  const geminiAccounts = $derived(
    (geminiAuthDetails?.accounts ?? []).filter((acc) => acc.connected),
  );
  const bestGeminiAccount = $derived(selectBestGeminiAccount(geminiAccounts));
  const activeGeminiAccountId = $derived.by(() => {
    if (!geminiAccounts.length) return geminiAuthDetails?.defaultAccountId || undefined;
    if (selectedGeminiAccount && geminiAccounts.some((acc) => acc.id === selectedGeminiAccount)) {
      return selectedGeminiAccount;
    }
    return bestGeminiAccount?.id ?? geminiAuthDetails?.defaultAccountId ?? geminiAccounts[0]?.id;
  });

  function formatGeminiAccountUsage(acc: AcpGeminiAccountInfo): string | undefined {
    const parts: string[] = [];
    if (acc.usage?.fiveHour) parts.push(`5h ${acc.usage.fiveHour.remainingPercent}%`);
    if (acc.usage?.weekly) parts.push(`wk ${acc.usage.weekly.remainingPercent}%`);
    return parts.length ? `${parts.join(" · ")} left` : undefined;
  }

  $effect(() => {
    const state = acpState;
    if (!state || state.connection !== "open") return;
    const cwd = untrack(() => workspace) || undefined;
    for (const agent of acpAgents) {
      void state.ensureCatalog(agent.id, cwd);
    }
  });

  const activeAcpCatalog = $derived(acpCatalogToModels(acpHints));
  const nativeGeminiFallbackModels: Model[] = [
    {
      id: "Neon",
      model: "Neon",
      displayName: "Neon",
      description: "Gemini Web (Native)",
      hidden: false,
      isDefault: true,
      supportedReasoningEfforts: [],
      defaultReasoningEffort: "",
      upgrade: null,
      upgradeInfo: null,
      availabilityNux: null,
      inputModalities: ["text", "image"],
      supportsPersonality: false,
    } as unknown as Model,
  ];
  let fetchedNativeGeminiModels = $state.raw<Model[]>();
  const nativeGeminiModels = $derived(
    fetchedNativeGeminiModels?.length ? fetchedNativeGeminiModels : nativeGeminiFallbackModels,
  );
  $effect(() => {
    const target = machine;
    if (target.connection !== "open") return;
    const ac = new AbortController();
    void target
      .request<ModelListResponse>(
        "model/list",
        { includeHidden: false, modelProvider: "gemini-web" },
        { signal: ac.signal },
      )
      .then((res) => {
        if (!ac.signal.aborted && res.data?.length) {
          fetchedNativeGeminiModels = res.data;
          if (
            untrack(() => selectedBackend) === "gemini-web" &&
            !res.data.some((m) => m.id === model || m.model === model)
          ) {
            const preferred = res.data.find((m) => m.isDefault) ?? res.data[0];
            if (preferred) model = preferred.model;
          }
        }
      })
      .catch(() => {});
    return () => ac.abort();
  });
  const modelProviders = $derived.by<ModelProviderGroup[]>(() => {
    const list: ModelProviderGroup[] = [
      { id: "mekugi", label: "Mekugi", kind: "mekugi", models: models ?? [] },
      {
        id: "gemini-web",
        label: "Gemini Web (Native)",
        kind: "gemini",
        ready: true,
        models: nativeGeminiModels,
      },
    ];
    for (const agent of acpAgents) {
      const cat = acpCatalogToModels(acpState?.agentConfigHints.get(agent.id));
      list.push({
        id: agent.id,
        label: agent.label,
        kind: agent.kind,
        models: cat.models,
        ready: agent.ready,
        error: agent.error || acpState?.agentCatalogErrors.get(agent.id) || undefined,
      });
    }
    return list;
  });

  let model = $state(
    savedDraft.model &&
      (!cachedModels || cachedModels.models.some((c) => (c.id || c.model) === savedDraft.model))
      ? savedDraft.model
      : (cachedModels?.defaultModel ?? savedDraft.model ?? ""),
  );
  let effort = $state(untrack(() => machine.draft.effort) ?? "");
  const activeModelValue = $derived(
    isNativeGeminiWeb
      ? nativeGeminiModels.some((m) => m.id === model || m.model === model)
        ? model
        : (nativeGeminiModels.find((m) => m.isDefault)?.model ?? nativeGeminiModels[0].model)
      : activeAcpAgent
        ? activeAcpCatalog.modelConfigId
          ? (acpConfigs[activeAcpCatalog.modelConfigId] ?? activeAcpCatalog.currentModel)
          : activeAcpCatalog.currentModel
        : model,
  );
  const activeEffortValue = $derived(
    isNativeGeminiWeb
      ? ""
      : activeAcpAgent
        ? activeAcpCatalog.effortConfigId
          ? (acpConfigs[activeAcpCatalog.effortConfigId] ?? activeAcpCatalog.currentEffort)
          : activeAcpCatalog.currentEffort
        : effort,
  );
  const activeModeValue = $derived(
    activeAcpAgent
      ? activeAcpCatalog.modeConfigId
        ? (acpConfigs[activeAcpCatalog.modeConfigId] ?? activeAcpCatalog.currentMode)
        : acpMode || activeAcpCatalog.currentMode
      : "",
  );
  const activeModeLabel = $derived(
    activeAcpCatalog.modes.find((m) => m.id === activeModeValue)?.name ?? activeModeValue,
  );

  const workspaces = $derived.by(() => {
    const paths = new Set<string>();
    if (activeAcpAgent?.defaultCwd) paths.add(activeAcpAgent.defaultCwd);
    for (const row of acpState?.rows ?? []) {
      if (row.thread.workspace && !parseWorktree(row.thread.workspace))
        paths.add(row.thread.workspace);
    }
    for (const session of machine.sessions ?? []) {
      if (session.workspace && !parseWorktree(session.workspace)) paths.add(session.workspace);
      if (paths.size === 20) break;
    }
    return [...paths];
  });
  let selectedWorkspace = $state(savedDraft.workspace ?? untrack(() => view.workspace));
  const workspace = $derived(
    selectedWorkspace ?? activeAcpAgent?.defaultCwd ?? workspaces[0] ?? "",
  );
  const workspaceAdmitted = $derived(workspaces.includes(workspace));
  let profile = $state(initialProfile);
  let text = $state(savedDraft.text);
  let menu = $state<ReturnType<typeof CompletionMenu>>();
  let field = $state<ReturnType<typeof DraftField>>();
  let caret = $state<number>();
  let fileRequest = $state<AbortController>();
  let wantsSkills = $state(false);
  let presetSlots = $state.raw<ThreadPresetsListResponse["presets"]>();
  let presetError = $state<string>();
  let skillText = savedDraft.text;
  let skills = $state<SelectedSkill[]>(savedDraft.skills ?? []);
  let userEditedModel = false;
  let userEditedEffort = false;
  let userEditedProfile = false;
  let userEditedWorkspace = false;
  let explicitCwd = false;
  let desiredModel = $state<string>();
  let desiredEffort = $state<string>();
  let desiredProfile = $state<string>();
  let pendingFromThread = $state<string>();

  $effect(() => {
    if (view.machine !== machine.id || (!view.newThread && !view.newAcp)) return;
    const hasMessage = !!view.message;
    const hasConfig = !!(view.fromThread || view.model || view.effort || view.profile || view.cwd);
    if (!hasMessage && !hasConfig) return;
    untrack(() => {
      if (hasMessage) {
        const prefill = consumeMessage();
        if (prefill && !text.trim()) {
          text = prefill;
          queueMicrotask(() => document.getElementById("new-text")?.focus());
        }
      }
      if (hasConfig) {
        const cfg = consumeNewThreadConfig();
        if (cfg) {
          if (cfg.cwd && !userEditedWorkspace) {
            explicitCwd = true;
            selectedWorkspace = cfg.cwd;
          }
          if (cfg.profile && !userEditedProfile) {
            desiredProfile = cfg.profile;
            if (profiles?.some((p) => (p.id ?? "") === cfg.profile)) {
              void load(cfg.profile);
            }
          }
          if (cfg.model && !userEditedModel) {
            desiredModel = cfg.model;
            if (!models || models.some((c) => modelId(c) === cfg.model)) {
              model = cfg.model;
            }
          }
          if (cfg.effort && !userEditedEffort) {
            desiredEffort = cfg.effort;
            effort = cfg.effort;
          }
          if (cfg.fromThread) {
            pendingFromThread = cfg.fromThread;
          }
        }
      }
    });
  });

  $effect(() => {
    const threadId = pendingFromThread;
    if (!threadId || owner.connection !== "open") return;
    pendingFromThread = undefined;
    const request = new AbortController();
    void owner
      .request<ThreadReadResponse>(
        "thread/read",
        { threadId, includeTurns: false },
        { signal: request.signal },
      )
      .then(({ thread }) => {
        if (request.signal.aborted || disposed) return;
        if (thread.cwd && !userEditedWorkspace && !explicitCwd) {
          selectedWorkspace = thread.cwd;
        }
        if (thread.model && !userEditedModel && !desiredModel) {
          desiredModel = thread.model;
          if (!models || models.some((c) => modelId(c) === thread.model)) {
            model = thread.model;
          }
        }
        if (thread.reasoningEffort && !userEditedEffort && !desiredEffort) {
          desiredEffort = thread.reasoningEffort;
          effort = thread.reasoningEffort;
        }
        if (thread.modelProvider && !userEditedProfile && !desiredProfile && profiles?.length) {
          const match = profiles.find((p) => p.providerId === thread.modelProvider);
          if (match && (match.id ?? "") !== profile) {
            desiredProfile = match.id ?? "";
            void load(desiredProfile);
          }
        }
      })
      .catch(() => {
        // Original thread may not exist on this machine; fall back silently to defaults.
      });
    return () => request.abort();
  });

  $effect(() => {
    skills = skillsAfterEdit(skillText, text, skills);
    skillText = text;
  });
  const shell = $derived(!activeAcpAgent && text.startsWith("!"));
  const emptyShell = $derived(shell && !text.slice(1).trim());
  let items = $state<PendingAttachment[]>(savedDraft.items);
  let pathing = $state(false);
  // Keep a reported error only until this draft changes.
  let error = $derived.by((): string | undefined => {
    void text;
    void items;
    return undefined;
  });
  let progress = $state("");
  let controller = $state<AbortController>();
  let tray = $state<ReturnType<typeof Attachments>>();
  let disposed = false;
  let opened = false;
  const touch = matchMedia("(pointer: coarse)").matches;
  const modelId = (m: Model) => m.id || m.model;
  const connected = $derived(
    activeAcpAgent ? acpState?.connection === "open" : machine.connection === "open",
  );
  const busy = $derived(!!controller);
  const speech = new Dictation(
    () => machine,
    () => {
      // A new thread's workspace can change independently of its profile.
      void workspace;
      if (shell || busy || !connected) return;
      if (selectedBackend === "gemini-web") {
        return { provider: "gemini-web" };
      }
      if (selectedBackend !== "mekugi") {
        if (activeAcpAgent?.kind === "gemini" && activeGeminiAccountId)
          return { agentId: activeAcpAgent.id, accountId: activeGeminiAccountId };
        return activeAcpAgent?.kind === "agy" ? { agentId: activeAcpAgent.id } : undefined;
      }
      if (
        models &&
        !loadingCatalog &&
        profiles?.find((p) => (p.id ?? "") === profile)?.providerId === "openai"
      )
        return { profile: profile || undefined };
    },
    (value, submit, position) => {
      if (!field?.insertDictation(value, position)) return;
      if (submit && ready && !/^[!/]/.test(text.trimStart())) void start();
    },
  );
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
    if (owner.connection === "open" && !catalogLoaded && !modelController && !loadError) {
      catalogLoaded = true;
      untrack(() => load());
    }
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
    const switching = next !== undefined;
    if (switching && next !== profile) {
      profile = next;
      const cached = owner.cachedModels.get(next);
      models = cached?.models;
      if (cached) {
        model = cached.defaultModel;
        effort = "";
        loadingCatalog = false;
      } else {
        model = "";
        effort = "";
        loadingCatalog = true;
      }
    } else if (!models) {
      loadingCatalog = true;
    }
    if (!switching) {
      const preferred = desiredProfile ?? (profiles ? profile : savedDraft.profile);
      const result = await hub.startProfiles(owner, preferred, pending.signal);
      if (pending.signal.aborted) return;
      if ("error" in result) {
        modelController = undefined;
        loadingCatalog = false;
        if (!models) {
          catalogLoaded = false;
          loadError = result.error;
        }
        return;
      }
      profiles = result.profiles;
      if (result.profile !== profile) {
        profile = result.profile;
        const cached = owner.cachedModels.get(result.profile);
        models = cached?.models;
        if (cached) {
          model = cached.defaultModel;
          effort = "";
          loadingCatalog = false;
        } else {
          model = "";
          effort = "";
          loadingCatalog = true;
        }
      }
    }
    const result = await hub.startModels(owner, profile, pending.signal);
    if (pending.signal.aborted) return;
    modelController = undefined;
    loadingCatalog = false;
    if ("error" in result) {
      if (!models) {
        catalogLoaded = false;
        loadError = result.error;
      }
      return;
    }
    models = result.models;
    const preferredModel = !userEditedModel && desiredModel ? desiredModel : model;
    if (preferredModel && models.some((candidate) => modelId(candidate) === preferredModel)) {
      model = preferredModel;
      if (!userEditedEffort && desiredEffort) effort = desiredEffort;
      return;
    }
    model = result.defaultModel;
    effort = "";
  }

  function selectBackend(id: string) {
    selectedBackend = id;
    error = undefined;
    if (id === "gemini-web") {
      if (view.newAcp) compose(machine.id);
      if (!nativeGeminiModels.some((m) => m.id === model || m.model === model)) {
        const preferred =
          nativeGeminiModels.find((m) => m.isDefault) ?? nativeGeminiModels[0];
        if (preferred) model = preferred.model;
      }
      effort = "";
    } else if (id === "mekugi") {
      compose(machine.id);
      if (nativeGeminiModels.some((m) => m.id === model || m.model === model)) {
        const fallback = models?.find((m) => m.isDefault)?.model ?? models?.[0]?.model ?? "";
        model = fallback;
        effort = "";
      }
    } else {
      composeAcp(machine.id, id);
    }
  }

  async function startAcp() {
    if (!activeAcpAgent || !acpState || controller || !connected || !workspace.trim()) return;
    if (!text.trim() && !activeItems.length) {
      error = "Write a first message or attach a file.";
      return;
    }
    const pending = new AbortController();
    controller = pending;
    error = undefined;
    progress = `Starting ${activeAcpAgent.label} session…`;
    try {
      const draft = await prepareAcpDraft(
        text,
        items,
        activeAcpAgent.agentCapabilities?.promptCapabilities,
        pending.signal,
      );
      pending.signal.throwIfAborted();
      const result = await acpState.createAndSend(
        activeAcpAgent.id,
        workspace.trim(),
        draft.text,
        draft.images,
        {
          textAttachments: draft.textAttachments,
          files: draft.files,
          modeId: acpMode || undefined,
          geminiContext: isGeminiWeb ? geminiContext : undefined,
          accountId: activeAcpAgent.kind === "gemini" ? activeGeminiAccountId : undefined,
          configSelections: Object.keys(acpConfigs).length ? acpConfigs : undefined,
        },
      );
      if (disposed) return;
      if ("error" in result) {
        error = result.error;
        return;
      }
      opened = true;
    } catch (failure) {
      if (!pending.signal.aborted)
        error = failure instanceof Error ? failure.message : "Could not attach files.";
    } finally {
      controller = undefined;
      progress = "";
    }
  }

  async function start() {
    if (speech.phase) return;
    if (activeAcpAgent) {
      await startAcp();
      return;
    }
    if (
      controller ||
      (!isNativeGeminiWeb && (loadingCatalog || !models)) ||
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
        profile: isNativeGeminiWeb ? undefined : profile || undefined,
        model: isNativeGeminiWeb ? model || "gemini-web" : model,
        modelProvider: isNativeGeminiWeb ? "gemini-web" : undefined,
        effort: isNativeGeminiWeb ? undefined : effort || undefined,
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
  const sendable = $derived(
    connected &&
      !busy &&
      !!workspace.trim() &&
      (!!activeAcpAgent ||
        isNativeGeminiWeb ||
        (!loadingCatalog && !fileRequest && !tray?.checkingPath() && !!models && !emptyShell)),
  );
  const ready = $derived(sendable && (!!text.trim() || !!activeItems.length));
</script>

<section
  class="grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)] content-center overflow-y-auto py-4 pb-[9dvh] max-sm:grid-rows-[1fr_auto] max-sm:content-stretch max-sm:pb-safe-2"
  aria-labelledby="new-heading"
>
  <div class="mx-auto w-full max-w-column px-6 max-sm:contents">
    <div
      class="mb-7 grid justify-items-center gap-2 text-center max-sm:mb-0 max-sm:max-w-80 max-sm:place-self-center max-sm:py-6"
    >
      {#if activeAcpAgent}
        {#if activeAcpAgent.kind === "agy" || activeAcpAgent.kind === "gemini"}
          <AgyMark size={36} kind={activeAcpAgent.kind} class="mb-1" />
        {:else}
          <span
            class="mb-1 flex size-9 items-center justify-center rounded-card bg-raised text-ink"
          >
            <AgyMark size={24} kind={activeAcpAgent.kind} />
          </span>
        {/if}
      {:else}
        <img src="/icon-64.png" alt="" class="mb-1 size-9" />
      {/if}
      <h1
        id="new-heading"
        class="text-[2.38rem] leading-[1.16] font-[515] tracking-[-0.053em] text-ink focus:outline-none max-sm:text-[1.95rem]"
        tabindex="-1"
      >
        {activeAcpAgent
          ? `What should ${activeAcpAgent.label} work on?`
          : "What should main work on?"}
      </h1>
    </div>
    <div class="min-w-0 max-sm:px-4">
      <div class="mb-1.5 flex min-w-0 flex-wrap items-center justify-between gap-2 text-muted">
        {#if !isGeminiWeb}
          <div class="flex min-w-0 flex-wrap items-center gap-1.5">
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
              onchange={(nextMachine) => {
                if (
                  activeAcpAgent &&
                  acp.readyAgents(nextMachine).some((a) => a.id === activeAcpAgent.id)
                ) {
                  composeAcp(nextMachine, activeAcpAgent.id);
                } else {
                  compose(nextMachine);
                }
              }}
            />
          </div>
        {/if}
        {#if models || activeAcpAgent || (connected && workspaces.length > 0)}
          <!-- A path shows its folder name; the list and title show it whole. -->
          <Picker
            class="min-w-0 shrink"
            label={isGeminiWeb ? "Workspace" : `Workspace on ${machine.label}`}
            title={workspace}
            icon="folder"
            entry="Workspace path"
            path
            text={basename(workspace) || "Choose a workspace"}
            bind:value={
              () => workspace,
              (path) => {
                userEditedWorkspace = true;
                selectedWorkspace = path;
              }
            }
            groups={[
              {
                choices: workspaces.map((path) => ({
                  value: path,
                  label: basename(path),
                  detail: path,
                })),
              },
            ]}
            disabled={busy || !!speech.phase}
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
        {skills}
        bind:caret
        bind:fileRequest
        bind:error
        bind:wantsSkills
        presetsAvailable={!activeAcpAgent}
        presetSlots={activeAcpAgent ? undefined : presetSlots}
        acpMode={Boolean(activeAcpAgent)}
        acpCommands={activeAcpAgent ? [] : undefined}
        acpSearchFiles={activeAcpAgent
          ? (query, signal) =>
              acpState && workspace
                ? acpState.searchFiles(workspace, query, signal)
                : Promise.resolve([])
          : undefined}
        {workspace}
        models={activeAcpAgent ? undefined : models}
        effort={activeAcpAgent ? undefined : effort}
        disabled={busy || !connected || !!speech.phase}
        onskill={(replacement, skill) => {
          skills = [...skillsAfterEdit(skillText, replacement, skills), skill];
          skillText = replacement;
        }}
      />

      <ComposerCard
        {speech}
        {sendable}
        draft={text}
        offset={speech.phase ? (field?.dictationOffset() ?? text.length) : 0}
        focus={() => field?.focus()}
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
          previewTarget={activeAcpAgent
            ? undefined
            : { machine, workspace, deferUnadmitted: !workspaceAdmitted }}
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
            skills={activeAcpAgent ? [] : skills}
            {onkeydown}
            onpaste={(event) => {
              if (busy || shell) return;
              const rawFiles = event.clipboardData?.files?.length
                ? Array.from(event.clipboardData.files)
                : Array.from(event.clipboardData?.items ?? [])
                    .filter((item) => item.kind === "file")
                    .map((item) => item.getAsFile())
                    .filter((file): file is File => file !== null);
              if (!rawFiles.length) return;
              if (!event.clipboardData?.types.includes("text/plain")) event.preventDefault();
              tray?.add(rawFiles);
            }}
            disabled={busy}
            placeholder={shell
              ? `Shell command on ${machine.label}`
              : activeAcpAgent
                ? `Message ${activeAcpAgent.label}…`
                : "Message main…"}
          />
        </div>
        <InputGroup.Addon
          align="block-end"
          class="{composerTools} cursor-default flex-wrap gap-1 text-body font-normal select-auto"
        >
          {#if activeAcpAgent}
            <Button
              variant="quiet"
              icon="attach"
              label="Attach files"
              tooltip
              disabled={busy}
              onclick={() => tray?.pick()}
            />
            {#if isGeminiWeb}
              <Button
                variant={geminiContext ? "primary" : "quiet"}
                label="Mekugi context"
                title={geminiContext
                  ? "On: send workspace, instruction files and Devbox guidance to Gemini"
                  : "Off: send only your messages and attachments to Gemini"}
                aria-pressed={geminiContext}
                tooltip
                disabled={busy}
                shape="round"
                onclick={() => (geminiContext = !geminiContext)}
              >
                <CodeXml class="size-4" aria-hidden="true" />
              </Button>
            {/if}
          {:else if shell}
            <Button
              variant="quiet"
              icon="close"
              label="Exit shell"
              tooltip
              disabled={busy}
              onclick={() => (text = text.slice(1))}
            >
              Shell
            </Button>
          {:else}
            <Menu label="More ways to start" icon="plus" disabled={busy}>
              {#snippet children(close)}
                <MenuItem
                  icon="attach"
                  onclick={() => {
                    close();
                    tray?.pick();
                  }}
                >
                  Attach files
                </MenuItem>
                <MenuItem
                  icon="folder"
                  onclick={() => {
                    close();
                    pathing = true;
                  }}
                >
                  Attach path on {machine.label}
                </MenuItem>
              {/snippet}
            </Menu>
          {/if}
          {#if profiles?.length || models || acpAgents.length}
            <div class="flex min-w-0 flex-1 items-center justify-end gap-1">
              {#if !activeAcpAgent && !isNativeGeminiWeb && profiles?.length}
                <Picker
                  class="min-w-0 shrink text-body"
                  label="Profile"
                  title="Model profile"
                  value={profile}
                  groups={[{ choices: profileChoices(profiles) }]}
                  disabled={busy}
                  confirmed
                  onchange={(next) => {
                    userEditedProfile = true;
                    void load(next);
                  }}
                />
              {/if}
              {#if models || acpAgents.length || modelProviders.length}
                <ModelControl
                  providers={modelProviders}
                  activeProvider={isNativeGeminiWeb ? "gemini-web" : activeAcpAgent ? activeAcpAgent.id : "mekugi"}
                  models={isNativeGeminiWeb ? nativeGeminiModels : activeAcpAgent ? activeAcpCatalog.models : (models ?? [])}
                  model={activeModelValue}
                  effort={activeEffortValue}
                  showEffort={!isNativeGeminiWeb}
                  profile={activeAcpAgent ? activeModeLabel : undefined}
                  automatic={!activeAcpAgent && !isNativeGeminiWeb}
                  disabled={busy || (!activeAcpAgent && !isNativeGeminiWeb && loadingCatalog)}
                  onprovider={(nextProvider) => selectBackend(nextProvider)}
                  onmodel={(value, providerId) => {
                    userEditedModel = true;
                    const target =
                      providerId ??
                      (isNativeGeminiWeb ? "gemini-web" : activeAcpAgent ? activeAcpAgent.id : "mekugi");
                    if (target === "gemini-web") {
                      if (selectedBackend !== "gemini-web") selectBackend("gemini-web");
                      model = value;
                      effort = "";
                    } else if (target !== "mekugi") {
                      if (activeAcpAgent?.id !== target) selectBackend(target);
                      const cat = acpCatalogToModels(acpState?.agentConfigHints.get(target));
                      if (cat.modelConfigId) {
                        acpConfigs = { ...acpConfigs, [cat.modelConfigId]: value };
                      }
                    } else {
                      if (selectedBackend !== "mekugi") selectBackend("mekugi");
                      model = value;
                      effort = "";
                    }
                  }}
                  oneffort={(value) => {
                    userEditedEffort = true;
                    if (activeAcpAgent) {
                      if (activeAcpCatalog.effortConfigId) {
                        acpConfigs = { ...acpConfigs, [activeAcpCatalog.effortConfigId]: value };
                      }
                    } else {
                      effort = value;
                    }
                  }}
                >
                  {#snippet extra()}
                    {#if activeAcpAgent?.kind === "gemini" && geminiAccounts.length > 0}
                      <Picker
                        label="Account"
                        title="Gemini account"
                        value={activeGeminiAccountId ?? ""}
                        groups={[
                          {
                            choices: geminiAccounts.map((acc) => ({
                              value: acc.id,
                              label: acc.email || acc.id,
                              detail: formatGeminiAccountUsage(acc),
                            })),
                          },
                        ]}
                        disabled={busy}
                        confirmed
                        onchange={(val) => {
                          selectedGeminiAccount = val;
                        }}
                      />
                    {/if}
                    {#if activeAcpAgent && activeAcpCatalog.modes.length}
                      <Picker
                        label="Mode"
                        title="Session mode"
                        value={activeModeValue}
                        groups={[
                          {
                            choices: activeAcpCatalog.modes.map((m) => ({
                              value: m.id,
                              label: m.name,
                              detail: m.description,
                            })),
                          },
                        ]}
                        disabled={busy}
                        confirmed
                        onchange={(val) => {
                          if (activeAcpCatalog.modeConfigId) {
                            acpConfigs = { ...acpConfigs, [activeAcpCatalog.modeConfigId]: val };
                          } else {
                            acpMode = val;
                          }
                        }}
                      />
                    {/if}
                  {/snippet}
                </ModelControl>
              {/if}
            </div>
          {:else if connected && !loadError}
            <span class="{chip} border-dashed" role="status">Loading workspaces and models…</span>
          {/if}
          {#if !models && !acpAgents.length}<span class="flex-1 max-sm:hidden"></span>{/if}
          {#if busy}<Button variant="quiet" onclick={() => controller?.abort()}>Cancel</Button>{/if}
          {#if speech.available && !speech.phase}
            <Button
              variant="quiet"
              shape="round"
              size="lg"
              label="Dictate"
              aria-keyshortcuts={shortcuts.keys("Dictate")}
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
            icon="send"
            label={shell
              ? "Start thread and run shell command"
              : activeAcpAgent
                ? `Start ${activeAcpAgent.label} session`
                : "Start thread"}
            size="lg"
            disabled={!ready || !!speech.phase}
          />
        </InputGroup.Addon>
      </ComposerCard>
      <div class="px-1 text-small has-[>*]:pt-2.5" aria-live="polite">
        {#if error}
          <ComposerError bind:error focus={() => field?.focus()} />
        {:else if presetError}
          <Alert>{presetError}</Alert>
        {:else if progress}
          <p class="text-muted">{progress}</p>
        {:else if !connected}
          <p class={machine.state.tone === "alert" ? "text-negative" : "text-muted"}>
            {machine.label}: {machine.state.text}. {machine.error ?? ""}
          </p>
        {:else if loadError}
          <p class="text-negative">
            {loadError}
            <button type="button" class="underline" onclick={() => load()}>Retry</button>
          </p>
        {/if}
      </div>
    </div>
  </div>
</section>
