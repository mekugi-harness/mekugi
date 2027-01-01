<script lang="ts">
  import ThreadActions from "./ThreadActions.svelte";
  import { shortcuts } from "./shortcuts.svelte";
  import { setContext, tick, untrack } from "svelte";
  import { MediaQuery, SvelteSet } from "svelte/reactivity";
  import { acp } from "./acp.svelte";
  import type { AcpStreamAdapter, AcpStreamFixture } from "./acp-stream.svelte";
  import AgyMark from "./AgyMark.svelte";
  import type { InitialInput } from "./attachments";
  import { commandFileLookup, resolveCommandPath, type CommandFileLookup } from "./command";
  import Code from "./Code.svelte";
  import Composer from "./Composer.svelte";
  import { detailLinks, type DetailLink } from "./detail-link";
  import { uiHostActions, type UiHostAction } from "./figures/ui/actions";
  import DetailsPanel from "./DetailsPanel.svelte";
  import { matchReviewedFile, workspacePath } from "./diff";
  import type DiffPanelComponent from "./DiffPanel.svelte";
  import DisplayPopover from "./DisplayPopover.svelte";
  import { basename, statusText } from "./format";
  import MachineTarget from "./MachineTarget.svelte";
  import { prewarmHighlighter } from "./highlight";
  import { hub, type Machine } from "./hub.svelte";
  import { threadUndoKey, undo } from "./undo.svelte";
  import { editEntryPaths, isEditEntry } from "./kinds";
  import LiveSource from "./LiveSource.svelte";
  import * as DialogPrimitive from "./ui/dialog";
  import {
    INSPECTOR_MIN,
    clampInspectorWidth,
    defaultInspectorWidth,
    maxInspectorWidth,
    paneLayout,
  } from "./pane-layout.svelte";
  import { preferences } from "./preferences.svelte";
  import PaneResizer from "./ui/PaneResizer.svelte";
  import Prompt from "./Prompt.svelte";
  import {
    GEMINI_WEB,
    type Entry,
    type ModelListResponse,
    type ThreadForkResponse,
  } from "./protocol";
  import { PERSISTENT_EFFORT, resolveSideChatEffortAfterPersistent } from "./persistent";
  import Roster from "./Roster.svelte";
  import { semantic } from "./semantic.svelte";
  import SessionFeatures from "./SessionFeatures.svelte";
  import type ContextBreakdownComponent from "./ContextBreakdown.svelte";
  import SessionInfo from "./SessionInfo.svelte";
  import { markdownImages } from "./markdown";
  import { streams } from "./stream.svelte";
  import ThreadDocks from "./ThreadDocks.svelte";
  import Transcript from "./Transcript.svelte";
  import { errorText } from "./transport";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import Dialog from "./ui/Dialog.svelte";
  import ErrorBoundary from "./ui/ErrorBoundary.svelte";
  import { codeBlock } from "./ui/styles";
  import SessionTitle from "./SessionTitle.svelte";
  import { selectAcp, show, view } from "./view.svelte";

  let {
    machine,
    id,
    acpAgent,
    acpFixture,
    acpAdapter,
    initial,
    oninitial,
    sidebar,
    onsidebar,
    ontitle,
  }: {
    machine: Machine;
    id: string;
    acpAgent?: string;
    acpFixture?: AcpStreamFixture;
    acpAdapter?: AcpStreamAdapter;
    initial?: InitialInput;
    oninitial: () => void;
    sidebar: boolean;
    onsidebar: () => void;
    ontitle?: (title: string) => void;
  } = $props();

  let selectedQuestion = $state<string>();
  let panel = $state<"agents" | "changes" | "details" | undefined>();
  let inspectorHeader = $state<HTMLElement>();
  let dock = $state<HTMLElement>();
  let inspectorOpener: HTMLElement | undefined;
  let selectedEntry = $state<Entry | undefined>();
  let selectedLink = $state<DetailLink>();
  let focusChangePath = $state<string>();
  let hiddenHooks = $state(0);
  let contextOpen = $state(false);
  let forkError = $state<string>();
  let wall = $state(Date.now());
  // Measure before the dock consumes space so toggling it cannot change its own breakpoint.
  let paneWidth = $state(0);
  const narrow = $derived(paneWidth < 928);
  const inspectorMax = $derived(maxInspectorWidth(paneWidth));
  const inspectorWidth = $derived(
    paneLayout.inspectorWidth != null
      ? clampInspectorWidth(paneLayout.inspectorWidth, paneWidth)
      : defaultInspectorWidth(paneWidth),
  );
  const phone = new MediaQuery("(width < 40rem)");
  let composer = $state<ReturnType<typeof Composer>>();

  type OneOff = { thread: string; initial?: InitialInput; firstTurn?: string };
  let oneOffs = $state.raw(new Map<string, OneOff>());
  let selectedSide = $state.raw<{ main: string; thread: string }>();
  let sideChanging = $state(false);
  let sideError = $state<string>();
  const tabId = $props.id();
  const oneOff = $derived(oneOffs.get(id));
  const displayed = $derived(selectedSide?.main === id ? selectedSide.thread : id);
  const showingSide = $derived(displayed !== id);
  let AcpStreamAdapterClass = $state.raw<typeof AcpStreamAdapter>();
  let DiffPanelModal = $state.raw<typeof DiffPanelComponent>();
  let ContextBreakdownModal = $state.raw<typeof ContextBreakdownComponent>();
  $effect(() => {
    if (acpAgent && !acpAdapter && !AcpStreamAdapterClass) {
      void import("./acp-stream.svelte").then((mod) => {
        AcpStreamAdapterClass = mod.AcpStreamAdapter;
      });
    }
  });
  $effect(() => {
    if (panel === "changes" && !DiffPanelModal) {
      void import("./DiffPanel.svelte").then((mod) => {
        DiffPanelModal = mod.default;
      });
    }
  });
  $effect(() => {
    if (contextOpen && !ContextBreakdownModal) {
      void import("./ContextBreakdown.svelte").then((mod) => {
        ContextBreakdownModal = mod.default;
      });
    }
  });
  const stream = $derived(streams.current);
  const acpStream = $derived(
    acpAdapter ??
      (acpAgent && AcpStreamAdapterClass
        ? new AcpStreamAdapterClass(machine, acpAgent, id, acpFixture)
        : undefined),
  );
  const activeStream = $derived(acpStream ?? stream);
  setContext(markdownImages, () => activeStream);
  const firstInput = $derived(showingSide ? oneOff?.initial : initial);
  const transcriptEntries = $derived.by(() => {
    if (acpStream) return acpStream.transcriptEntries;
    const first = firstInput;
    if (
      !first ||
      first.started.thread.id !== displayed ||
      first.draftError ||
      first.text.startsWith("!") ||
      first.text.startsWith("/")
    )
      return stream.transcriptEntries;
    return [
      ...stream.transcriptEntries,
      { seq: -1, position: -1, turn: 1, kind: "user", text: first.text || "Attachments" },
    ];
  });

  const needsWallClock = $derived(
    panel === "agents" ||
      machine.connection === "connecting" ||
      machine.connection === "reconnecting" ||
      activeStream.hydrating ||
      !!activeStream.activeTurnId ||
      !!activeStream.status.running,
  );
  $effect(() => {
    prewarmHighlighter();
  });
  $effect(() => {
    if (!needsWallClock) return;
    wall = Date.now();
    const timer = setInterval(() => (wall = Date.now()), 1000);
    return () => clearInterval(timer);
  });

  function focusCurrentThread() {
    if (showingSide) return;
    if (acpAgent) acp.focusSession(machine.id, acpAgent, id);
    else hub.focusThread(machine.id, id);
  }
  function handleWindowBlur() {
    hub.clearThreadFocus();
  }
  function handleWindowFocus() {
    if (document.hidden) return;
    if (
      document.activeElement instanceof Element &&
      document.activeElement.closest("[data-thread-reader]")
    ) {
      focusCurrentThread();
    }
  }
  let content = $state<HTMLDivElement>();
  // Selecting transcript text blurs the editor before the action is clicked.
  let referenceInput: { field: Element; question?: string } | undefined;

  function trackFocus(event: Event) {
    const target = event.target;
    if (target instanceof Element && content?.contains(target)) {
      const field = target.closest("#composer-text, [data-prompt] textarea, [data-prompt] input");
      if (field) referenceInput = { field, question: currentQuestion?.key };
    }
    if (event.target instanceof Element && event.target.closest("[data-thread-reader]")) {
      focusCurrentThread();
    } else hub.clearThreadFocus();
  }
  function handleVisibilityChange() {
    if (document.hidden) hub.clearThreadFocus();
    else handleWindowFocus();
  }
  $effect(() => {
    document.addEventListener("pointerdown", trackFocus, true);
    document.addEventListener("focusin", trackFocus, true);
    window.addEventListener("blur", handleWindowBlur);
    window.addEventListener("focus", handleWindowFocus);
    document.addEventListener("visibilitychange", handleVisibilityChange);
    return () => {
      document.removeEventListener("pointerdown", trackFocus, true);
      document.removeEventListener("focusin", trackFocus, true);
      window.removeEventListener("blur", handleWindowBlur);
      window.removeEventListener("focus", handleWindowFocus);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  });

  $effect(() => {
    const agent = acpAgent;
    const main = id;
    const thread = displayed;
    const owner = machine;
    if (agent) {
      const fixture = acpFixture;
      const acpState = fixture ? undefined : acp.machines.get(owner.id);
      untrack(() => {
        inspectorOpener = undefined;
        selectedEntry = undefined;
        selectedLink = undefined;
        panel = undefined;
        if (!fixture && acpState) void acpState.attachSession(agent, main);
      });
      return () => {
        hub.clearThreadFocus(owner.id, `acp:${agent}:${main}`);
        if (!fixture && acpState) untrack(() => acpState.detachSession(agent, main));
      };
    }
    untrack(() => {
      const side = showingSide ? oneOff : undefined;
      // Project turn/completed (including summary-only notifications) before
      // the control decides whether to request a composer prediction.
      streams.connect(thread, owner, (side?.initial ?? initial)?.started, side?.firstTurn);
      semantic.connect(thread, owner, main);
      inspectorOpener = undefined;
      selectedEntry = undefined;
      selectedLink = undefined;
      contextOpen = false;
      forkError = undefined;
    });
    return () => {
      hub.clearThreadFocus(owner.id, main);
      streams.release(thread, owner);
      semantic.release(thread, owner);
    };
  });

  $effect(() => {
    if (!acpStream) return;
    void acpStream.projection;
    untrack(() => acpStream.syncFigures());
  });

  $effect(() => {
    // Opening the thread is a read action. Background turn completion is not.
    const agent = acpAgent;
    const main = id;
    const owner = machine;
    if (agent && !acpFixture) untrack(() => acp.focusSession(owner.id, agent, main));
  });

  $effect(() => {
    if (acpAgent) return;
    const current = stream;
    const attached = current.attached;
    if (
      displayed === id &&
      current.threadId === id &&
      semantic.connection === "open" &&
      (attached || !current.hydrating)
    ) {
      const reviewable = attached && current.session?.modelProvider !== GEMINI_WEB;
      void untrack(() => semantic.reviewHooks(reviewable));
    }
  });

  $effect(() => {
    if (acpAgent) return;
    const current = stream;
    const latestTurnId = current.latestCompletedTurnId;
    if (
      displayed === id &&
      current.threadId === id &&
      current.attached &&
      !current.activeTurnId &&
      semantic.connection === "open" &&
      !semantic.awaitingHookReview &&
      latestTurnId
    ) {
      untrack(() => semantic.requestCatchUpPrediction(latestTurnId));
    }
  });

  const session = $derived(acpAgent ? acpStream?.session : stream.session);
  const sessionTitle = $derived(
    acpStream
      ? acpStream.session.title ||
          (acpStream.session.workspace ? basename(acpStream.session.workspace) : undefined) ||
          acpStream.agentLabel
      : session?.title ||
          machine.sessions?.find((thread) => thread.id === id)?.title ||
          (session?.workspace ? basename(session.workspace) : undefined) ||
          id,
  );
  const title = $derived(showingSide ? "One-off" : sessionTitle);
  $effect(() => {
    ontitle?.(sessionTitle);
  });
  const root = $derived(
    acpStream
      ? acpStream.rootAgent
      : (stream.roster.agents.find((a) => a.name === "/root") ?? stream.roster.agents[0]),
  );
  const inspectorTabs = $derived(
    acpStream ? (["agents", "details"] as const) : (["agents", "changes", "details"] as const),
  );
  const status = $derived(statusText(activeStream.status));
  const acpPermissions = $derived(acpStream?.pendingPermissions ?? []);
  let respondingPerm = $state<string>();

  async function respondAcpPermission(requestId: string, optionId?: string) {
    if (!acpStream) return;
    respondingPerm = requestId;
    try {
      await acpStream.respondPermission(requestId, optionId);
    } finally {
      if (respondingPerm === requestId) respondingPerm = undefined;
    }
  }
  const questionChannel = $derived(
    (acpStream
      ? acpStream.questions
      : [...semantic.prompts.questions, ...stream.main.questions]
    ).flatMap((call) =>
      call.questions.map((question, index) => ({
        call,
        index,
        key: JSON.stringify([call.threadId, call.id, question.id]),
      })),
    ),
  );
  const questionPosition = $derived(
    Math.max(
      0,
      questionChannel.findIndex((item) => item.key === selectedQuestion),
    ),
  );
  const currentQuestion = $derived(questionChannel[questionPosition]);
  const hasPrompts = $derived(!!(semantic.prompts.approvals.length || questionChannel.length));
  const followUp = $derived.by(() => {
    const source = acpStream ?? semantic;
    if (source.machine !== machine || source.threadId !== displayed || firstInput) return;
    const entry = source.followUp;
    if (!entry) return;
    return {
      seq: entry.seq,
      edit: (query: string) => composer?.editFollowUp(query),
      async send(query: string) {
        if (source !== (acpStream ?? semantic) || source.followUp !== entry)
          return "This follow-up is no longer available.";
        if (!acpStream) return semantic.sendInput(query, [], { followUp: entry });
        await acpStream.sendFollowUp(query);
        return undefined;
      },
    };
  });
  const net = $derived(acpStream ? undefined : stream.reviewOverview.counts.Net);
  const hasChanges = $derived(
    acpStream
      ? false
      : !!(
          stream.review?.turns?.length ||
          stream.review?.fileCount ||
          stream.reviewOverview.fileCount
        ),
  );

  $effect(() => {
    if (panel !== "changes" && stream.reviewCaller) stream.selectChangeCaller("");
  });

  $effect(() =>
    semantic.retainAsyncPromptDrafts(acpStream ? acpStream.questions : stream.main.questions),
  );

  const changeWorkspace = $derived(stream.review?.workspace ?? session?.workspace ?? "");

  type ReviewedPathIndex = {
    candidates: { path: string }[];
    exact: Map<string, string>;
  };

  function buildReviewedPathIndex(paths: Iterable<string>, workspace: string): ReviewedPathIndex {
    const candidates: { path: string }[] = [];
    const seen = new Set<string>();
    const exact = new Map<string, string>();
    for (const path of paths) {
      if (!path || seen.has(path)) continue;
      seen.add(path);
      candidates.push({ path });
      if (!exact.has(path)) exact.set(path, path);
      const rel = workspacePath(path, workspace);
      if (rel && !exact.has(rel)) exact.set(rel, path);
    }
    return { candidates, exact };
  }

  const currentChangeIndex = $derived.by(() =>
    buildReviewedPathIndex(
      [
        ...(stream.review?.files ?? []).map((file) => file.path),
        ...(stream.review?.filePaths ?? []),
        ...(stream.review?.turns?.flatMap((turn) => turn.filePaths) ?? []),
      ],
      changeWorkspace,
    ),
  );
  const allChangeIndex = $derived.by(() => {
    const overviewPaths = stream.reviewOverview.filePaths ?? [];
    if (!overviewPaths.length) return currentChangeIndex;
    return buildReviewedPathIndex(
      [...currentChangeIndex.candidates.map((candidate) => candidate.path), ...overviewPaths],
      changeWorkspace,
    );
  });

  function resolveChangePath(paths: string[], currentOnly = false): string | undefined {
    const index = currentOnly ? currentChangeIndex : allChangeIndex;
    if (!index.candidates.length) return undefined;
    for (const target of paths) {
      const normalized = target.replace(/^\.\//, "");
      if (!normalized) continue;
      const targetRel = workspacePath(normalized, changeWorkspace);
      const direct =
        index.exact.get(target) ?? index.exact.get(normalized) ?? index.exact.get(targetRel);
      if (direct) return direct;
      if (normalized.startsWith("/")) continue;
      const match = matchReviewedFile(index.candidates, normalized, changeWorkspace);
      if (match) return match.path;
    }
    return undefined;
  }

  function hasSavedChange(paths: string[]): boolean {
    return resolveChangePath(paths) !== undefined;
  }

  const fileWorkspace = $derived(session?.workspace);
  const commandFiles = $derived.by(() => {
    const active = activeStream;
    const owner = machine;
    const thread = displayed;
    const workspace = fileWorkspace;
    if (
      active.machine !== owner ||
      active.threadId !== thread ||
      active.connection !== "open" ||
      !workspace
    )
      return undefined;
    const files = new SvelteSet<string>();
    const lifetime = new AbortController();
    const pending = new Set<string>();
    const inFlight = new Set<string>();
    // Only mounted Markdown spellings are eligible for a retry. A normalized
    // match schedules a check, never permission to open the file.
    const candidates = new Map<string, { paths: Map<string, number>; sequence?: number }>();
    const missing = new Set<string>();
    let checking = false;

    async function checkFiles() {
      while (pending.size && !lifetime.signal.aborted) {
        const paths: string[] = [];
        for (const path of pending) {
          paths.push(path);
          pending.delete(path);
          inFlight.add(path);
          if (paths.length === 32) break;
        }
        try {
          const result =
            "file" in active
              ? await active.file(paths, lifetime.signal)
              : await owner.resource<{ paths: string[] }>(
                  "file",
                  { thread, body: { paths } },
                  { signal: lifetime.signal },
                );
          if (!lifetime.signal.aborted) {
            const found = new Set(result.paths);
            for (const path of paths) {
              if (found.has(path)) {
                files.add(path);
                missing.delete(path);
                pending.delete(path);
              } else {
                files.delete(path);
                if (candidates.get(resolveCommandPath(path, workspace))?.paths.has(path))
                  missing.add(path);
              }
            }
          }
        } catch {
          // The transcript remains readable if the workspace is unavailable.
        } finally {
          for (const path of paths) inFlight.delete(path);
        }
      }
      checking = false;
    }

    function enqueue(path: string) {
      pending.add(path);
      if (!checking) {
        checking = true;
        queueMicrotask(() => void checkFiles());
      }
    }

    let unsubscribe: (() => void) | undefined;
    function saved(path: string, sequence?: number) {
      const candidate = candidates.get(path);
      if (!candidate) return;
      if (sequence !== undefined) {
        if (candidate.sequence !== undefined && sequence <= candidate.sequence) return;
        candidate.sequence = sequence;
      }
      for (const spelling of candidate.paths.keys()) {
        // If a check started before this edit, queue one trailing retry.
        // A positive response cancels it.
        if (missing.has(spelling) || (inFlight.has(spelling) && !files.has(spelling)))
          enqueue(spelling);
      }
    }

    return {
      has: (path: string) => files.has(path),
      check(paths: string[]) {
        for (const path of paths) if (!inFlight.has(path)) enqueue(path);
      },
      watch(path: string) {
        if (!candidates.size && "onSavedFile" in active) {
          unsubscribe = active.onSavedFile({
            needsCheck: () => missing.size > 0 || inFlight.size > 0,
            saved,
          });
        }
        const key = resolveCommandPath(path, workspace);
        let candidate = candidates.get(key);
        if (!candidate) candidates.set(key, (candidate = { paths: new Map() }));
        const { paths } = candidate;
        paths.set(path, (paths.get(path) ?? 0) + 1);
        if (!inFlight.has(path)) enqueue(path);
        return () => {
          const count = paths.get(path)! - 1;
          if (count) paths.set(path, count);
          else {
            paths.delete(path);
            missing.delete(path);
            if (!paths.size) candidates.delete(key);
            if (!candidates.size) unsubscribe?.();
          }
        };
      },
      stop: () => lifetime.abort(),
    };
  });

  $effect(() => {
    const files = commandFiles;
    return () => files?.stop();
  });

  setContext<CommandFileLookup>(commandFileLookup, () => commandFiles);

  function showInspector(next: NonNullable<typeof panel>, from = document.activeElement) {
    if (!narrow && from instanceof HTMLElement && !dock?.contains(from)) {
      inspectorOpener = from === document.body ? undefined : from;
    }
    panel = next;
  }

  async function closeInspector() {
    const closing = panel;
    const restore = dock?.contains(document.activeElement);
    const opener = inspectorOpener;
    inspectorOpener = undefined;
    panel = undefined;
    if (!closing || !restore) return;
    await tick();
    if (panel || !inspectorHeader?.isConnected) return;
    if (opener?.isConnected && opener.getClientRects().length)
      opener.focus({ preventScroll: true });
    if (document.activeElement === document.body) {
      const target =
        inspectorHeader.querySelector<HTMLButtonElement>(`[data-inspector-trigger="${closing}"]`) ??
        inspectorHeader.querySelector<HTMLButtonElement>('[data-inspector-trigger="agents"]');
      target?.focus();
    }
  }

  function openChanges(paths: string[] = [], from?: HTMLElement) {
    let clearedCaller = false;
    if (paths.length && stream.reviewCaller && !resolveChangePath(paths, true)) {
      stream.selectChangeCaller("");
      clearedCaller = true;
    }
    focusChangePath = resolveChangePath(paths) ?? paths[0];
    const opening = panel !== "changes";
    showInspector("changes", from);
    if (opening && !clearedCaller) stream.refreshChanges();
  }

  function openDetails(entry: Entry) {
    if (!entry.retainedFileChange && isEditEntry(entry) && hasChanges) {
      const target = resolveChangePath(editEntryPaths(entry));
      if (target) {
        openChanges([target]);
        return;
      }
    }
    selectedEntry = entry;
    selectedLink = undefined;
    showInspector("details");
  }

  setContext(detailLinks, (link: DetailLink) => {
    selectedEntry = undefined;
    selectedLink = link;
    showInspector("details");
  });

  function addReference(text: string, description: string, source: string): boolean {
    const last = referenceInput?.field;
    const active =
      last && content?.contains(last) && referenceInput?.question === currentQuestion?.key
        ? last
        : undefined;
    const answer = (
      active?.closest("[data-prompt]") ?? content
    )?.querySelector<HTMLTextAreaElement>("[data-prompt] textarea:enabled");
    if (answer && active?.id !== "composer-text") {
      answer.setRangeText(text, answer.selectionStart, answer.selectionEnd, "end");
      answer.dispatchEvent(new Event("input", { bubbles: true }));
      void tick().then(() => answer.focus());
    } else if (!composer?.addReference(text, description, source)) return false;
    if (narrow && panel === "details") panel = undefined;
    return true;
  }

  async function askSelection(text: string) {
    const owner = machine;
    const thread = displayed;
    if (narrow && panel === "details") panel = undefined;
    semantic.error = undefined;
    const error = await semantic.sendInput(`/btw ${text}`);
    if (error && semantic.machine === owner && semantic.threadId === thread) semantic.error = error;
  }

  const selectionActions = $derived(
    activeStream.connection === "open"
      ? {
          reference: addReference,
          ask:
            !acpStream &&
            session?.capabilities?.sideThread !== false &&
            semantic.machine === machine &&
            semantic.threadId === displayed
              ? askSelection
              : undefined,
        }
      : undefined,
  );

  setContext(uiHostActions, (action: UiHostAction) => {
    switch (action.kind) {
      case "open_change":
        openChanges([action.changeId]);
        break;
      case "open_file":
        selectedEntry = undefined;
        selectedLink = {
          kind: "file",
          path: action.path,
          label: action.path,
          range: action.line ? { first: action.line, last: action.line } : undefined,
        };
        showInspector("details");
        break;
      case "reference":
        addReference(action.text, "Answer UI", "ui");
        break;
      case "draft_prompt":
        composer?.draftPrompt(action.text);
        break;
      case "submit_choice":
        break;
    }
  });

  const currentSession = $derived(!!session && session.thread === displayed);
  const displayedStateId = $derived(acpStream?.stateId ?? displayed);
  const remotePinned = $derived(
    acpStream?.machineState?.rows.find((row) => row.stateId === displayedStateId)?.pinned,
  );
  const canAct = $derived(currentSession && activeStream.connection === "open");
  const canArchive = $derived(
    canAct &&
      !!composer &&
      !undo.isHidden(threadUndoKey(machine.id, displayedStateId)) &&
      (!acpStream || !hub.isArchived(machine.id, acpStream.stateId)),
  );
  function scheduleArchive() {
    const owner = machine;
    const stateId = displayedStateId;
    const main = id;
    const isAcp = !!acpStream;
    const targetSide = showingSide;
    undo.schedule({
      targetKey: threadUndoKey(owner.id, stateId),
      label: targetSide ? "One-off archived" : "Thread archived",
      title,
      machine: owner.label,
      icon: "archive",
      commit: () =>
        isAcp
          ? hub.archiveAcpThread(owner.id, stateId)
          : targetSide
            ? closeOneOff(owner, main, stateId, "thread/archive")
            : hub.archiveThread(owner, stateId),
    });
  }
  function onkeydown(event: KeyboardEvent) {
    if (event.defaultPrevented) return;
    const action = shortcuts.match(event);
    if (action === "Archive thread") {
      if (
        !canArchive ||
        Array.from(document.querySelectorAll('[role="dialog"],[role="alertdialog"]')).some(
          (dialog) => dialog.checkVisibility(),
        ) ||
        inspectorHeader?.closest("[inert]")
      )
        return;
      event.preventDefault();
      if (!event.repeat) scheduleArchive();
      return;
    }
    if (action === "Hooks" || action === "Debug") {
      event.preventDefault();
      if (action === "Hooks") preferences.toggleHooks();
      else preferences.toggleDebug();
      return;
    }
    if (action === "Inspector") {
      event.preventDefault();
      if (panel) void closeInspector();
      else if (acpStream) {
        if (selectedEntry || selectedLink) showInspector("details");
      } else showInspector("agents");
    }
  }

  async function openOneOff(draft: Omit<InitialInput, "started" | "onstarted">) {
    if (session?.capabilities?.sideThread === false)
      return "This provider does not support One-off.";
    if (sideChanging) return "One-off is already changing.";
    const owner = machine;
    const main = id;
    const previous = oneOff;
    sideChanging = true;
    sideError = undefined;
    try {
      const created = await owner.request<ThreadForkResponse>("thread/fork", {
        threadId: main,
        threadSource: "mekugi_side",
        excludeTurns: true,
      });
      if (created.reasoningEffort === PERSISTENT_EFFORT) {
        try {
          const catalog = await owner.request<ModelListResponse>("model/list", {
            includeHidden: false,
            threadId: created.thread.id,
          });
          const model = (catalog.data ?? []).find(
            (item) => item.id === created.model || item.model === created.model,
          );
          const fallback = resolveSideChatEffortAfterPersistent(model);
          if (fallback) {
            await owner.request("thread/settings/update", {
              threadId: created.thread.id,
              effort: fallback,
            });
            created.reasoningEffort = fallback;
          }
        } catch {
          // Keep the forked side thread usable if model catalog lookup fails.
        }
      }
      if (previous) {
        try {
          await owner.request("thread/delete", { threadId: previous.thread });
        } catch (error) {
          await owner.request("thread/delete", { threadId: created.thread.id }).catch(() => {});
          throw error;
        }
      }
      const side: OneOff = { thread: created.thread.id };
      side.initial = {
        ...draft,
        started: created,
        onstarted: (turn) => {
          const current = oneOffs.get(main);
          if (current?.thread !== side.thread) return;
          oneOffs = new Map(oneOffs).set(main, { ...current, firstTurn: turn });
          stream.showFrom(side.thread, turn);
        },
      };
      oneOffs = new Map(oneOffs).set(main, side);
      if ((id === main && owner === machine) || selectedSide?.main === main) {
        selectedSide = { main, thread: side.thread };
      }
      return undefined;
    } catch (error) {
      return errorText(error, true);
    } finally {
      sideChanging = false;
    }
  }

  async function closeOneOff(
    owner: Machine,
    main: string,
    threadId: string,
    method: "thread/delete" | "thread/archive" = "thread/delete",
  ) {
    if (oneOffs.get(main)?.thread !== threadId || sideChanging) return;
    sideChanging = true;
    sideError = undefined;
    try {
      await owner.request(method, { threadId });
      const remaining = new Map(oneOffs);
      remaining.delete(main);
      if (selectedSide?.main === main) selectedSide = undefined;
      oneOffs = remaining;
      if (id === main) {
        await tick();
        composer?.focus();
      }
      return undefined;
    } catch (error) {
      sideError = errorText(error, true);
      return sideError;
    } finally {
      sideChanging = false;
    }
  }

  function navigateTabs(event: KeyboardEvent) {
    const button = event.currentTarget as HTMLButtonElement;
    const tabs = [
      ...(button.parentElement?.querySelectorAll<HTMLButtonElement>('[role="tab"]') ?? []),
    ];
    const current = tabs.indexOf(button);
    if (current < 0) return;
    const next =
      event.key === "Home"
        ? 0
        : event.key === "End"
          ? tabs.length - 1
          : event.key === "ArrowRight"
            ? (current + 1) % tabs.length
            : event.key === "ArrowLeft"
              ? (current + tabs.length - 1) % tabs.length
              : -1;
    if (next < 0) return;
    event.preventDefault();
    tabs[next]?.focus();
  }
</script>

<svelte:window {onkeydown} />

{#snippet inspectorActions(close?: () => void)}
  <Button
    variant="quiet"
    icon="agents"
    label="Agents ({activeStream.roster.agents.length})"
    title="Agents"
    tooltip={!close}
    data-inspector-trigger="agents"
    aria-pressed={panel === "agents"}
    onclick={(event) => {
      close?.();
      if (panel === "agents") void closeInspector();
      else showInspector("agents", event.currentTarget);
    }}
  >
    <span class="hidden @min-[860px]/chrome:inline max-sm:inline">Agents</span>
    {#if activeStream.roster.agents.length > 1}
      <span class="text-small font-medium tabular-nums max-sm:hidden">
        {activeStream.roster.agents.length}
      </span>
    {/if}
  </Button>
  {#if !acpStream}
    <Button
      variant="quiet"
      icon="diff"
      label="Changes"
      title="Changes"
      tooltip={!close}
      data-inspector-trigger="changes"
      aria-pressed={panel === "changes"}
      onclick={(event) => {
        close?.();
        if (panel === "changes") void closeInspector();
        else openChanges([], event.currentTarget);
      }}
    >
      <span class="hidden @min-[860px]/chrome:inline max-sm:inline">Changes</span>
      {#if net && (net.Added || net.Removed)}
        <span
          class="hidden font-mono text-small font-medium tabular-nums @min-[720px]/chrome:inline"
        >
          <span class="text-positive">+{net.Added}</span>
          <span class="text-negative">−{net.Removed}</span>
        </span>
      {:else if stream.review?.fileCount}
        <span class="text-small font-medium tabular-nums max-sm:hidden">
          {stream.review.fileCount}
        </span>
      {/if}
    </Button>
  {/if}
  {#if selectedEntry || selectedLink}
    <Button
      variant="quiet"
      icon="inspector"
      label="Details"
      title="Details"
      tooltip
      data-inspector-trigger="details"
      aria-pressed={panel === "details"}
      onclick={(event) => {
        close?.();
        if (panel === "details") void closeInspector();
        else showInspector("details", event.currentTarget);
      }}
    />
  {/if}
  {#if session}
    <DisplayPopover
      {hiddenHooks}
      predictionsAvailable={!showingSide && session?.modelProvider !== GEMINI_WEB}
    />
  {/if}
{/snippet}

<div class="flex min-h-0 flex-1 flex-col">
  <header
    bind:this={inspectorHeader}
    class="@container/chrome flex h-bar flex-none items-center gap-2 border-b border-rule px-4 pt-safe max-sm:gap-0 max-sm:px-1 touch:[&_button]:min-h-11 touch:[&_button]:min-w-11"
  >
    {#if !sidebar}
      <Button variant="quiet" icon="sidebar" label="Show sidebar" onclick={onsidebar} />
    {/if}
    <div class="flex min-w-0 flex-1 items-center gap-2 max-sm:gap-0">
      <div class="min-w-0 max-w-[40%] shrink-0 max-sm:max-w-none max-sm:flex-1">
        <MachineTarget {machine} threadTitle={title} />
      </div>
      <span class="text-muted max-sm:hidden" aria-hidden="true">/</span>
      {#if session}
        <SessionTitle {title}>
          {#snippet children(close, visible)}
            {#if phone.current}
              <div
                class="flex flex-wrap items-center justify-between border-b border-rule px-2 py-1"
              >
                {@render inspectorActions(close)}
              </div>
            {/if}
            <SessionInfo
              {session}
              {root}
              {status}
              {machine}
              {visible}
              skipDiagnostics={!!acpStream}
              runtimeFlags={acpStream?.runtimeFlags}
              alert={activeStream.status.alert}
            >
              {#if visible && !acpStream}
                <SessionFeatures {machine} thread={session.thread} />
              {/if}
            </SessionInfo>
          {/snippet}
        </SessionTitle>

        {#key machine.id + ":" + displayedStateId}
          <ThreadActions
            placement="title"
            native={session}
            {machine}
            id={displayed}
            {title}
            agent={acpStream}
            {remotePinned}
            side={showingSide}
            onerror={(error) => (forkError = error)}
            disabled={!canAct}
            archiveDisabled={!canArchive}
            onarchive={scheduleArchive}
          />
        {/key}
      {:else}
        <h1 class="min-w-0 truncate text-base font-semibold max-sm:sr-only" {title}>{title}</h1>
      {/if}
    </div>
    <div class="flex flex-none items-center gap-0.5 text-muted max-sm:gap-0">
      {#if !phone.current || !session}
        {@render inspectorActions()}
      {/if}
    </div>
  </header>

  {#if forkError}<Alert class="mx-4 mt-3">{forkError}</Alert>{/if}

  {#if oneOff}
    {@const conversationTab =
      "min-w-20 rounded-t-control border-b-2 border-transparent px-3 py-1 text-muted transition-colors hover:bg-active hover:text-ink aria-selected:border-accent aria-selected:text-ink max-sm:min-h-11"}
    <div class="mx-auto flex w-full max-w-column items-center gap-1 px-6 pt-2 max-sm:px-4">
      <div
        role="tablist"
        aria-label="Conversation"
        class="flex min-w-0 flex-1 gap-1 border-b border-rule"
      >
        <button
          type="button"
          role="tab"
          class={conversationTab}
          id={tabId + "-main"}
          aria-selected={!showingSide}
          tabindex={!showingSide ? 0 : -1}
          onkeydown={navigateTabs}
          onclick={() => (selectedSide = undefined)}
        >
          Main
        </button>
        <button
          type="button"
          role="tab"
          class={conversationTab}
          id={tabId + "-oneoff"}
          aria-selected={showingSide}
          tabindex={showingSide ? 0 : -1}
          onkeydown={navigateTabs}
          onclick={() => (selectedSide = { main: id, thread: oneOff.thread })}
        >
          One-off
        </button>
      </div>
      <Button
        variant="quiet"
        size="sm"
        icon="close"
        label="Close One-off"
        disabled={sideChanging || machine.connection !== "open"}
        onclick={() => closeOneOff(machine, id, oneOff.thread)}
      />
    </div>
    {#if sideError}
      <div class="mx-auto w-full max-w-column px-6 pt-1 max-sm:px-4">
        <Alert>{sideError}</Alert>
      </div>
    {/if}
  {/if}
  {#if !acpStream && stream.gone}
    <div class="grid flex-1 place-content-center p-6 text-center">
      <Alert>{stream.gone.text}</Alert>
    </div>
  {:else}
    <div
      bind:clientWidth={paneWidth}
      class="flex min-h-0 flex-1 portrait:flex-col"
      role={oneOff ? "tabpanel" : undefined}
      aria-labelledby={oneOff ? tabId + (showingSide ? "-oneoff" : "-main") : undefined}
    >
      <div
        bind:this={content}
        class="thread-content @container flex min-h-0 min-w-0 flex-1 flex-col"
      >
        {#if !acpStream && semantic.hookReviewError}
          <div class="px-4 py-2">
            <Alert>{semantic.hookReviewError}</Alert>
          </div>
        {/if}
        {#if activeStream.error}
          <div class="thread-column pt-3">
            <Alert>{activeStream.error}</Alert>
          </div>
        {/if}
        <div class="@container/thread-panes flex min-h-0 flex-1">
          <div class="flex min-h-0 min-w-0 flex-1 flex-col @min-[40rem]/thread-panes:flex-row">
            <div class="flex min-h-0 min-w-0 flex-1 flex-col" data-thread-reader>
              <ErrorBoundary label="Transcript" resetKey={machine.id + ":" + displayed}>
                <Transcript
                  entries={transcriptEntries}
                  {followUp}
                  transcript={activeStream}
                  owner={view.agent ?? "/root"}
                  workspace={session?.workspace}
                  jumps={activeStream.jumps}
                  onhiddenhooks={(count) => (hiddenHooks = count)}
                  onchanges={hasChanges ? openChanges : undefined}
                  hasSavedChange={hasChanges ? hasSavedChange : undefined}
                  onselect={openDetails}
                  {selectionActions}
                />
              </ErrorBoundary>
            </div>
            {#if !acpStream && preferences.liveDiff && stream.connection === "open"}
              {#key stream}
                <ErrorBoundary label="Live diff">
                  <LiveSource
                    previews={stream.live}
                    owner={view.agent ?? "/root"}
                    onsaved={(path) => {
                      stream.selectChangeCaller("");
                      openChanges([path]);
                    }}
                  />
                </ErrorBoundary>
              {/key}
            {/if}
          </div>
        </div>
        {#key machine.id + ":" + displayed}
          <ErrorBoundary label="Thread docks" class="thread-column">
            <ThreadDocks
              stream={activeStream}
              onedit={(source, id) => composer?.editMessage(source, id)}
            />
          </ErrorBoundary>
        {/key}
        {#if !acpStream && hasPrompts}
          <ErrorBoundary
            label="Prompts"
            resetKey={machine.id + ":" + displayed}
            class="thread-column"
          >
            <div
              class="thread-column grid max-h-[50dvh] scroll-pb-14 gap-2 overflow-y-auto overscroll-y-contain pt-2"
            >
              {#each semantic.prompts.approvals.slice(0, 1) as approval (approval.id)}
                <Prompt
                  item={approval}
                  count={semantic.prompts.approvals.length}
                  unavailable={stream.connection !== "open"}
                />
              {/each}
              {#if currentQuestion}
                {#key currentQuestion.call.blocking ? currentQuestion.call.id : currentQuestion.key}
                  <Prompt
                    item={currentQuestion.call}
                    questionIndex={currentQuestion.index}
                    position={questionPosition}
                    total={questionChannel.length}
                    onquestion={(index) => {
                      const target = questionChannel.find(
                        (item) => item.call === currentQuestion.call && item.index === index,
                      );
                      if (target) selectedQuestion = target.key;
                    }}
                    onprevious={() => {
                      const prev = questionChannel[questionPosition - 1];
                      if (prev) selectedQuestion = prev.key;
                    }}
                    onnext={() => {
                      const next = questionChannel[questionPosition + 1];
                      if (next) selectedQuestion = next.key;
                    }}
                    unavailable={stream.connection !== "open" ||
                      (currentQuestion.call.requestId === undefined && semantic.awaitingHookReview)}
                  />
                {/key}
              {/if}
            </div>
          </ErrorBoundary>
        {/if}
        {#if acpStream && (acpPermissions.length > 0 || currentQuestion)}
          <ErrorBoundary
            label="Prompts"
            resetKey={machine.id + ":" + displayed}
            class="thread-column"
          >
            <div
              class="thread-column grid max-h-[50dvh] scroll-pb-14 gap-2 overflow-y-auto overscroll-y-contain pt-2"
            >
              {#each acpPermissions as perm (perm.requestId)}
                <div
                  role="region"
                  aria-label="Permission request"
                  class="flex flex-col gap-2.5 rounded-control bg-raised px-3.5 py-3"
                >
                  <div class="flex min-w-0 items-center justify-between gap-2">
                    <div class="min-w-0">
                      <div class="text-small font-medium text-ink">
                        {perm.params.toolCall?.title ?? "Permission requested"}
                      </div>
                      {#if perm.params.toolCall?.kind}
                        <div class="text-label text-muted">{perm.params.toolCall.kind}</div>
                      {/if}
                    </div>
                    <span
                      class="rounded-full bg-accent/15 px-2 py-0.5 text-label font-medium text-accent"
                    >
                      Approval needed
                    </span>
                  </div>
                  {#if perm.params.toolCall?.rawInput}
                    {@const raw = perm.params.toolCall.rawInput as Record<string, unknown>}
                    {@const details = typeof raw === "string" ? raw : raw.details}
                    {@const json = typeof details !== "string"}
                    {@const text = json ? JSON.stringify(raw, null, 2) : details}
                    {#if text}
                      <pre
                        class="{codeBlock} max-h-48 px-3 py-2 whitespace-pre-wrap wrap-anywhere"><Code
                          code={text}
                          lang={json ? "json" : undefined}
                        /></pre>
                    {/if}
                  {/if}
                  <div class="flex flex-wrap items-center gap-1.5">
                    {#each perm.params.options as opt (opt.optionId)}
                      <Button
                        size="sm"
                        variant={opt.kind?.startsWith("allow") ? "primary" : "quiet"}
                        disabled={respondingPerm === perm.requestId}
                        onclick={() => void respondAcpPermission(perm.requestId, opt.optionId)}
                      >
                        {opt.name}
                      </Button>
                    {/each}
                  </div>
                </div>
              {/each}
              {#if currentQuestion}
                {#key currentQuestion.key}
                  <Prompt
                    item={currentQuestion.call}
                    questionIndex={currentQuestion.index}
                    position={questionPosition}
                    total={questionChannel.length}
                    onquestion={(index) => {
                      const target = questionChannel.find(
                        (item) => item.call === currentQuestion.call && item.index === index,
                      );
                      if (target) selectedQuestion = target.key;
                    }}
                    onprevious={() => {
                      const prev = questionChannel[questionPosition - 1];
                      if (prev) selectedQuestion = prev.key;
                    }}
                    onnext={() => {
                      const next = questionChannel[questionPosition + 1];
                      if (next) selectedQuestion = next.key;
                    }}
                    onanswer={(call, answers, signal) =>
                      acpStream.answerQuestions(call, answers, signal)}
                    unavailable={acpStream.connection !== "open"}
                  />
                {/key}
              {/if}
            </div>
          </ErrorBoundary>
        {/if}
        <div data-thread-reader>
          <ErrorBoundary
            label="Composer"
            resetKey={machine.id + ":" + displayed}
            class="thread-column"
          >
            <Composer
              bind:this={composer}
              {machine}
              thread={displayed}
              {acpStream}
              now={wall}
              input={acpStream ? undefined : stream.input}
              agent={view.agent ?? "/root"}
              role={root?.role}
              initial={acpStream ? undefined : firstInput}
              oninitial={() => {
                if (showingSide && oneOff)
                  oneOffs = new Map(oneOffs).set(id, { ...oneOff, initial: undefined });
                else oninitial();
              }}
              oneOffOpen={acpStream ? false : !!oneOff}
              inOneOff={acpStream ? false : showingSide}
              ononeoff={openOneOff}
              onarchive={scheduleArchive}
              oncontext={acpStream ? undefined : () => (contextOpen = true)}
              asking={acpStream
                ? acpPermissions.length > 0 || questionChannel.length > 0
                : hasPrompts}
              unavailable={activeStream.connection !== "open"
                ? machine.error || machine.state.text
                : undefined}
            />
          </ErrorBoundary>
        </div>
      </div>

      {#if panel}
        {#snippet panelContent()}
          {#if panel === "agents"}
            <div class="h-full overflow-y-auto px-3 pb-4">
              <Roster
                roster={activeStream.roster}
                lines={acpStream ? undefined : stream.rosterLines}
                {net}
                selected={acpStream ? "/root" : (view.agent ?? "/root")}
                now={wall}
                loading={activeStream.connection === "connecting"}
                onselect={(name) => {
                  if (acpStream) {
                    const target = acpStream.byName.get(name);
                    if (target?.thread && target.thread !== acpStream.threadId) {
                      selectAcp(machine.id, acpStream.agentId, target.thread);
                    }
                  } else {
                    show(name);
                  }
                }}
              />
            </div>
          {:else if panel === "changes" && DiffPanelModal}
            <DiffPanelModal
              review={stream.review}
              readReview={(ids, signal, cursor, path) =>
                stream.readReview(ids, signal, cursor, path)}
              caller={stream.review?.caller ?? ""}
              callers={stream.reviewOverview.callers}
              overview={stream.reviewOverview}
              callerLabel={(caller) => stream.label(caller)}
              oncaller={(caller) => stream.selectChangeCaller(caller)}
              cursor={stream.reviewCursor}
              loading={stream.reviewLoading}
              error={stream.reviewError}
              onpage={(signal) => void stream.moreChanges(signal)}
              onretry={() => stream.retryChanges()}
              focusPath={focusChangePath}
              onfocused={() => (focusChangePath = undefined)}
            />
          {:else if panel === "details" && (selectedEntry || selectedLink)}
            <DetailsPanel
              {acpStream}
              entry={selectedEntry}
              link={selectedLink}
              thread={displayed}
              {machine}
              onchanges={hasChanges ? openChanges : undefined}
              hasSavedChange={hasChanges ? hasSavedChange : undefined}
              {selectionActions}
              onclose={() => {
                void closeInspector();
                selectedEntry = undefined;
                selectedLink = undefined;
              }}
            />
          {/if}
        {/snippet}
        {#snippet inspector()}
          <div class="flex min-h-12 shrink-0 items-center border-b border-rule px-3">
            <div
              role="tablist"
              aria-label="Inspector"
              class="flex min-w-0 flex-1 items-stretch gap-3 self-stretch"
            >
              {#each inspectorTabs as target (target)}
                {#if target !== "details" || selectedEntry || selectedLink}
                  <button
                    type="button"
                    role="tab"
                    id={tabId + "-inspector-" + target}
                    aria-selected={panel === target}
                    aria-controls={tabId + "-inspector"}
                    tabindex={panel === target ? 0 : -1}
                    class="min-w-11 border-b-2 border-transparent text-body text-muted capitalize hover:text-ink aria-selected:border-ink aria-selected:text-ink"
                    onkeydown={navigateTabs}
                    onclick={() => {
                      if (target === "changes") openChanges();
                      else showInspector(target);
                    }}
                  >
                    {target}
                  </button>
                {/if}
              {/each}
            </div>
            {#if panel !== "details"}
              <Button
                variant="quiet"
                icon="close"
                label="Close inspector"
                tooltip
                onclick={closeInspector}
              />
            {/if}
          </div>
          <div
            role="tabpanel"
            id={tabId + "-inspector"}
            aria-labelledby={tabId + "-inspector-" + panel}
            class="min-h-0 flex-1"
          >
            <ErrorBoundary label="Inspector" resetKey={panel}>
              {@render panelContent()}
            </ErrorBoundary>
          </div>
        {/snippet}
        {#if narrow}
          <DialogPrimitive.Root
            open
            onOpenChange={(open) => {
              if (!open) void closeInspector();
            }}
          >
            <DialogPrimitive.Content
              showCloseButton={false}
              aria-describedby={undefined}
              class="flex h-[min(82dvh,52rem)] flex-col overflow-hidden bg-ground p-0 sm:landscape:top-[var(--topbar)] sm:landscape:right-0 sm:landscape:left-auto sm:landscape:h-[calc(100dvh-var(--topbar))] sm:landscape:max-h-none sm:landscape:w-[29rem] sm:landscape:translate-x-0 sm:landscape:translate-y-0 sm:landscape:rounded-none sm:portrait:top-auto sm:portrait:bottom-0 sm:portrait:left-0 sm:portrait:h-[60dvh] sm:portrait:w-full sm:portrait:translate-x-0 sm:portrait:translate-y-0 sm:portrait:rounded-b-none sm:portrait:pb-safe-4"
            >
              <DialogPrimitive.Title class="sr-only">
                {panel === "agents" ? "Agents" : panel === "changes" ? "Changes" : "Details"}
              </DialogPrimitive.Title>
              {@render inspector()}
            </DialogPrimitive.Content>
          </DialogPrimitive.Root>
        {:else}
          <PaneResizer
            class="portrait:hidden"
            label="Resize inspector"
            side="right"
            value={inspectorWidth}
            min={INSPECTOR_MIN}
            max={inspectorMax}
            onresize={(width) => paneLayout.setInspectorWidth(width)}
            onreset={() => paneLayout.resetInspectorWidth()}
          />
          <aside
            bind:this={dock}
            aria-label="Inspector"
            style:--inspector-width="{inspectorWidth}px"
            class="flex flex-none flex-col overflow-hidden border-rule bg-ground portrait:h-2/5 portrait:border-t landscape:w-[var(--inspector-width)] landscape:max-w-[calc(100%-360px)]"
          >
            {@render inspector()}
          </aside>
        {/if}
      {/if}
    </div>
  {/if}
</div>

{#if contextOpen && ContextBreakdownModal}
  <Dialog wide title="Context usage" onclose={() => (contextOpen = false)}>
    <ErrorBoundary label="Context usage" resetKey={displayed}>
      <ContextBreakdownModal {machine} thread={displayed} onclose={() => (contextOpen = false)} />
    </ErrorBoundary>
  </Dialog>
{/if}
