import { EMPTY_SELECTION, parseSelection, selectionHash, type Selection } from "./transport";
import { streams } from "./stream.svelte";

// Connection, logical thread and agent together identify this viewer's selection.
export const view = $state<Selection & { workspace?: string; workbench?: boolean }>(
  parseSelection(location.hash),
);

function restore(): void {
  Object.assign(
    view,
    { workspace: undefined, workbench: false },
    EMPTY_SELECTION,
    parseSelection(location.hash),
  );
}
addEventListener("popstate", restore);
addEventListener("hashchange", restore);

function go(selection: Selection, replace: boolean): void {
  const url = selectionHash(selection) || location.pathname + location.search;
  if (replace) history.replaceState(null, "", url);
  else history.pushState(null, "", url);
  Object.assign(view, { workspace: undefined, workbench: false }, EMPTY_SELECTION, selection);
}

// A phone with only one target doesn't need a machine chooser. Replace
// the empty route so Back can't loop through an automatic selection.
export function selectDefaultMachine(machine: string): void {
  go({ machine }, true);
}

// Switch both parts of the target in one history entry.
export function select(machine: string | undefined, session?: string): void {
  if (
    machine !== view.machine ||
    session !== view.session ||
    view.agent ||
    view.newThread ||
    view.acpAgent ||
    view.acpSession ||
    view.newAcp
  )
    go(
      {
        machine,
        session,
        allMachines: session && (!view.machine || view.allMachines) ? true : undefined,
      },
      false,
    );
}

export interface NewThreadPrefill {
  provider?: Selection["provider"];
  message?: string;
  fromThread?: string;
  model?: string;
  effort?: string;
  profile?: string;
  cwd?: string;
}

export function compose(
  machine: string,
  allMachines = view.allMachines,
  prefill?: NewThreadPrefill,
  focus = true,
): void {
  const hasPrefill = !!(
    prefill?.message ||
    prefill?.fromThread ||
    prefill?.model ||
    prefill?.effort ||
    prefill?.profile ||
    prefill?.cwd
  );
  if (
    machine !== view.machine ||
    !view.newThread ||
    view.acpAgent ||
    view.newAcp ||
    prefill?.provider !== view.provider ||
    hasPrefill
  ) {
    const workspace = machine === view.machine ? view.workspace : undefined;
    go(
      {
        machine,
        newThread: true,
        provider: prefill?.provider,
        allMachines,
        ...(prefill?.message ? { message: prefill.message } : {}),
        ...(prefill?.fromThread ? { fromThread: prefill.fromThread } : {}),
        ...(prefill?.model ? { model: prefill.model } : {}),
        ...(prefill?.effort ? { effort: prefill.effort } : {}),
        ...(prefill?.profile ? { profile: prefill.profile } : {}),
        ...(prefill?.cwd ? { cwd: prefill.cwd } : {}),
      },
      false,
    );
    view.workspace = workspace;
  }
  if (focus && typeof document !== "undefined")
    queueMicrotask(() => document.getElementById("new-text")?.focus());
}

export function selectAcp(
  machineId: string,
  agentId: string,
  sessionId: string,
  replace = false,
): void {
  if (
    machineId !== view.machine ||
    agentId !== view.acpAgent ||
    sessionId !== view.acpSession ||
    view.session ||
    view.newThread ||
    view.newAcp
  ) {
    go(
      {
        machine: machineId,
        acpAgent: agentId,
        acpSession: sessionId,
        allMachines: !view.machine || view.allMachines ? true : undefined,
      },
      replace,
    );
  }
}

export function composeAcp(
  machineId: string,
  agentId: string,
  allMachines = view.allMachines,
  message?: string,
): void {
  if (
    machineId !== view.machine ||
    agentId !== view.acpAgent ||
    !view.newAcp ||
    view.acpSession ||
    (message !== undefined && message !== view.message)
  ) {
    const workspace = machineId === view.machine ? view.workspace : undefined;
    go(
      {
        machine: machineId,
        acpAgent: agentId,
        newAcp: true,
        allMachines,
        ...(message ? { message } : {}),
      },
      false,
    );
    view.workspace = workspace;
  }
  if (typeof document !== "undefined")
    queueMicrotask(() => document.getElementById("new-text")?.focus());
}

export function show(agent: string | undefined, replace = false): void {
  const family = streams.current.family;
  const main = !agent || agent === "Main" || agent === "/root";
  const target = main ? undefined : streams.current.agent(agent);
  const thread = main ? family?.root : target?.thread;
  if (thread && !target?.nonAttachable && family?.threads.includes(thread)) open(thread, replace);
}

export function open(session: string | undefined, replace = false): void {
  if (session !== view.session || view.agent || view.acpAgent || view.acpSession || view.newAcp)
    go(
      {
        machine: view.allMachines && !session ? undefined : view.machine,
        session,
        allMachines: session ? view.allMachines : undefined,
      },
      replace,
    );
}

export function consumeMessage(): string | undefined {
  const message = view.message;
  if (!message) return undefined;
  view.message = undefined;
  const url = selectionHash(view) || location.pathname + location.search;
  history.replaceState(null, "", url);
  return message;
}

export function consumeNewThreadConfig(): NewThreadPrefill | undefined {
  const config: NewThreadPrefill = {
    fromThread: view.fromThread,
    model: view.model,
    effort: view.effort,
    profile: view.profile,
    cwd: view.cwd,
  };
  if (!config.fromThread && !config.model && !config.effort && !config.profile && !config.cwd) {
    return undefined;
  }
  view.fromThread = undefined;
  view.model = undefined;
  view.effort = undefined;
  view.profile = undefined;
  view.cwd = undefined;
  const url = selectionHash(view) || location.pathname + location.search;
  history.replaceState(null, "", url);
  return config;
}
