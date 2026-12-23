import { EMPTY_SELECTION, parseSelection, selectionHash, type Selection } from "./transport";
import { streams } from "./stream.svelte";

// Connection, logical thread and agent together identify this viewer's selection.
export const view = $state<Selection & { workspace?: string }>(parseSelection(location.hash));

function restore(): void {
  Object.assign(view, { workspace: undefined }, EMPTY_SELECTION, parseSelection(location.hash));
}
addEventListener("popstate", restore);
addEventListener("hashchange", restore);

function go(selection: Selection, replace: boolean): void {
  const url = selectionHash(selection) || location.pathname + location.search;
  if (replace) history.replaceState(null, "", url);
  else history.pushState(null, "", url);
  Object.assign(view, { workspace: undefined }, EMPTY_SELECTION, selection);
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

export function compose(machine: string, allMachines = view.allMachines): void {
  if (machine !== view.machine || !view.newThread || view.acpAgent || view.newAcp) {
    const workspace = machine === view.machine ? view.workspace : undefined;
    go({ machine, newThread: true, allMachines }, false);
    view.workspace = workspace;
  }
  if (typeof document !== "undefined")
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
): void {
  if (machineId !== view.machine || agentId !== view.acpAgent || !view.newAcp || view.acpSession) {
    const workspace = machineId === view.machine ? view.workspace : undefined;
    go({ machine: machineId, acpAgent: agentId, newAcp: true, allMachines }, false);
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
