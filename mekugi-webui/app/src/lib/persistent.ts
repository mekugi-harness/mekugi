import type { Model, ReasoningEffort } from "./protocol";

export const PERSISTENT_EFFORT: ReasoningEffort = "persistent";

const LUNA_RESERVE_MODEL = "gpt-reserve";

export function supportsPersistent(model: Model): boolean {
  if (model.hidden) return false;
  if (
    model.model.toLowerCase() === LUNA_RESERVE_MODEL ||
    model.id.toLowerCase() === LUNA_RESERVE_MODEL
  ) {
    return false;
  }
  return (
    model.supportedReasoningEfforts?.some(
      (option) => option.reasoningEffort === PERSISTENT_EFFORT,
    ) ?? false
  );
}

export function persistentModels(models: readonly Model[]): Model[] {
  return models.filter(supportsPersistent);
}

export function resolveEffortAfterPersistent(
  model: Model | undefined,
  previous?: string,
): ReasoningEffort | undefined {
  if (!model) return undefined;
  const supported = model.supportedReasoningEfforts ?? [];
  if (
    previous &&
    previous !== PERSISTENT_EFFORT &&
    supported.some((option) => option.reasoningEffort === previous)
  ) {
    return previous as ReasoningEffort;
  }
  if (model.defaultReasoningEffort && model.defaultReasoningEffort !== PERSISTENT_EFFORT) {
    return model.defaultReasoningEffort;
  }
  return supported.find(
    (option) => option.reasoningEffort && option.reasoningEffort !== PERSISTENT_EFFORT,
  )?.reasoningEffort;
}

export function resolveSideChatEffortAfterPersistent(
  model: Model | undefined,
): ReasoningEffort | undefined {
  if (!model) return undefined;
  const supported = model.supportedReasoningEfforts ?? [];
  if (model.defaultReasoningEffort && model.defaultReasoningEffort !== PERSISTENT_EFFORT) {
    return model.defaultReasoningEffort;
  }
  if (supported.some((option) => option.reasoningEffort === "medium")) {
    return "medium";
  }
  return supported.find(
    (option) => option.reasoningEffort && option.reasoningEffort !== PERSISTENT_EFFORT,
  )?.reasoningEffort;
}

export function formatEffortLabel(effort: string): string {
  return effort === PERSISTENT_EFFORT ? "∞ Persistent" : effort;
}
