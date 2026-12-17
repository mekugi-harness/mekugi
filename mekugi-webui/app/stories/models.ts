import type { Model } from "../src/lib/protocol";

const standard: Model = {
  id: "atlas",
  model: "atlas",
  displayName: "Atlas",
  description: "General reasoning",
  upgrade: null,
  upgradeInfo: null,
  availabilityNux: null,
  modelSpecialty: null,
  hidden: false,
  supportedReasoningEfforts: ["low", "medium", "high"].map((reasoningEffort) => ({
    reasoningEffort,
    description: "",
  })),
  defaultReasoningEffort: "medium",
  inputModalities: ["text"],
  supportsPersonality: false,
  multiAgentVersion: null,
  additionalSpeedTiers: [],
  serviceTiers: [],
  defaultServiceTier: null,
  availableAccessPrograms: null,
  isDefault: true,
};

export const models: Model[] = [
  standard,
  {
    ...standard,
    id: "atlas-mini",
    model: "atlas-mini",
    displayName: "Atlas Mini",
    isDefault: false,
    defaultReasoningEffort: "none",
  },
  {
    ...standard,
    id: "scribe",
    model: "scribe",
    displayName: "Scribe",
    isDefault: false,
    supportedReasoningEfforts: [],
  },
];
