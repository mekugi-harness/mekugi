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

export const geminiCatalog = {
  gemini: {
    selectedId: "ada@example.org",
    accounts: [
      {
        id: "ada@example.org",
        email: "ada@example.org",
        fiveHourRemaining: 85,
        weeklyRemaining: 75,
        resetAt: null,
      },
      {
        id: "backup@example.org",
        email: "backup@example.org",
        fiveHourRemaining: 30,
        weeklyRemaining: 50,
        resetAt: null,
      },
    ],
  },
  nextCursor: null,
  data: [
    {
      ...standard,
      model: "1",
      id: "1",
      displayName: "Gemini 3 Flash",
      supportedReasoningEfforts: [],
      isDefault: false,
    },
    {
      ...standard,
      model: "2",
      id: "2",
      displayName: "Gemini 3 Pro",
      supportedReasoningEfforts: [],
      isDefault: true,
    },
  ],
};
