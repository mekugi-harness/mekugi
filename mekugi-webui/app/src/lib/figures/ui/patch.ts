import type { AgentMessageDeltaNotification } from "@codex-protocol/v2/AgentMessageDeltaNotification";
import type { AgentUiSnapshot } from "@codex-protocol/v2/AgentUiSnapshot";
import { maxFigureBytes } from "../shared/model";

const utf8 = new TextEncoder();
const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

// Text seals the previous tail before the new patch. A missing revision
// needs a live resume, never an edit against a different JSON document.
export function patchUi(
  previous: AgentUiSnapshot | undefined,
  { delta, ui }: Pick<AgentMessageDeltaNotification, "delta" | "ui">,
  recover: () => void,
): AgentUiSnapshot | undefined {
  const base = delta ? undefined : previous;
  if (!ui) return base;
  const { revision, start, remove, insert } = ui;
  const current = base?.revision ?? 0;
  if (revision <= current) return base;
  if (revision !== current + 1) {
    recover();
    return base;
  }
  if (
    !Number.isSafeInteger(start) ||
    start < 0 ||
    !Number.isSafeInteger(remove) ||
    remove < 0 ||
    insert.length > maxFigureBytes
  )
    return base;
  const bytes = utf8.encode(base?.view);
  const end = start + remove;
  if (end > bytes.length || bytes.length - remove + utf8.encode(insert).length > maxFigureBytes)
    return base;
  try {
    // Decode separately so either offset splitting a scalar rejects the edit.
    const view =
      decoder.decode(bytes.subarray(0, start)) + insert + decoder.decode(bytes.subarray(end));
    return { revision, view };
  } catch {
    return base;
  }
}
