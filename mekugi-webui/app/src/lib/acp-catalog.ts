import type { AcpAgentCatalog, AcpConfigOption } from "./acp-transport";
import type { AcpProjectionState } from "./acp-projection";
import type { Model, ReasoningEffort } from "./protocol";

export interface AcpCatalogView {
  models: Model[];
  currentModel: string;
  currentEffort: string;
  modes: Array<{ id: string; name: string; description?: string }>;
  currentMode: string;
  modelConfigId?: string;
  effortConfigId?: string;
  modeConfigId?: string;
}

export function createAcpProjectionState(): AcpProjectionState {
  return {
    items: [],
    configOptions: [],
    availableCommands: [],
    pendingPermissions: [],
    seq: 0,
  };
}

function flattenConfigSelectOptions(
  option: AcpConfigOption | undefined,
): Array<{ value: string; name: string; description?: string }> {
  if (!option?.options?.length) return [];
  const out: Array<{ value: string; name: string; description?: string }> = [];
  for (const entry of option.options) {
    if ("options" in entry && Array.isArray(entry.options)) {
      for (const sub of entry.options) {
        out.push({
          value: sub.value,
          name: sub.name,
          description: sub.description,
        });
      }
    } else if ("value" in entry) {
      out.push({
        value: entry.value,
        name: entry.name,
        description: entry.description,
      });
    }
  }
  return out;
}

export function acpCatalogToModels(catalog?: AcpAgentCatalog): AcpCatalogView {
  const configOptions = catalog?.configOptions ?? [];
  const modelOpt = configOptions.find((o) => o.category === "model" || o.id === "model");
  const effortOpt = configOptions.find(
    (o) => o.category === "thought_level" || o.id === "thought_level",
  );
  const modeOpt = configOptions.find((o) => o.category === "mode" || o.id === "mode");

  const effortItems = flattenConfigSelectOptions(effortOpt);
  const supportedReasoningEfforts = effortItems.map((item) => ({
    reasoningEffort: item.value as ReasoningEffort,
    description: item.name,
  }));
  const currentEffort = effortOpt?.currentValue ?? effortItems[0]?.value ?? "";

  const modelItems = flattenConfigSelectOptions(modelOpt);
  const makeModel = (id: string, displayName: string, description: string): Model =>
    ({
      id,
      model: id,
      displayName,
      description,
      supportedReasoningEfforts,
      defaultReasoningEffort: (currentEffort || "medium") as ReasoningEffort,
      isDefault: false,
      hidden: false,
      upgrade: null,
      upgradeInfo: null,
      availabilityNux: null,
      modelSpecialty: null,
      inputModalities: ["text", "image"],
      supportsPersonality: false,
      supportedInApi: true,
      reasoningEffort: (currentEffort || "medium") as ReasoningEffort,
    }) as unknown as Model;

  const models: Model[] = modelItems.length
    ? modelItems.map((item) =>
        makeModel(item.value, item.name || item.value, item.description ?? ""),
      )
    : (catalog?.models?.availableModels ?? []).map((item) =>
        makeModel(item.modelId, item.name || item.modelId, item.description ?? ""),
      );

  const currentModel =
    modelOpt?.currentValue ?? catalog?.models?.currentModelId ?? models[0]?.id ?? "";

  const modeItems = flattenConfigSelectOptions(modeOpt);
  const modes: Array<{ id: string; name: string; description?: string }> = modeItems.length
    ? modeItems.map((item) => ({
        id: item.value,
        name: item.name || item.value,
        description: item.description,
      }))
    : (catalog?.modes?.availableModes ?? []);
  const currentMode = modeOpt?.currentValue ?? catalog?.modes?.currentModeId ?? modes[0]?.id ?? "";

  return {
    models,
    currentModel,
    currentEffort,
    modes,
    currentMode,
    modelConfigId: modelOpt?.id,
    effortConfigId: effortOpt?.id,
    modeConfigId: modeOpt?.id,
  };
}
