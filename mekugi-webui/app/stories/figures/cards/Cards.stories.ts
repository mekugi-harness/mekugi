import type { Meta, StoryObj } from "@storybook/svelte-vite";
import { expect, fn, userEvent } from "storybook/test";
import Transcript from "../../../src/lib/Transcript.svelte";

const meta = {
  title: "Visualizations/Cards",
  component: Transcript,
  args: { onselect: fn(), entries: [] },
} satisfies Meta<typeof Transcript>;
export default meta;
type Story = StoryObj<typeof meta>;
const thumbnail = {
  alt: "Recorder timeline with a partially played waveform",
  data: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAPAAAAC0CAIAAAAl/ja/AAAEoUlEQVR4nO3bwY3kRBiG4V60CSw5kMImsCeOIHEjCQ5EwYEkuK0ER4IhB2LgMFIzcvd42u0q11+fn+ew0mhmWmXX6+oau/fDp89fLpDim9EDgJYETRRBE0XQRBE0UQRNFEETRdBEETRRBE0UQRNF0EQRNFEETRRBE0XQRBE0UQRNFEETRdBEETRRBE0UQRNF0EQRNFEETRRBE0XQRBE0UQRNFEETRdBEETRRBE0UQRNF0EQRNFEETRRBE0XQRBE0UQRNFEETRdBEETRRBE0UQRNF0EQRNFEEzV4//fjD6CH8T9Ds8lJznaYFTRRBE0XQRKke9C9//zZ6CMykdNAvNU/X9HQDTlI66BlNehHGGBC0yaafo4O2gNGVLUd361eva7stQfe1/o7k/ao5QXOo3g/JywV98uUq+/AP+ODHEUE/Pkknfwuuc/h1Pmy0Vfeg60wSD9q5jo69GMptOZja8E+TCpoogiaKoIkiaKIImiiCZqTm90Oigu53t9t99B563OPLCbrfE5zbVz5b3xM9OMwJ+jBne/Y5/FnJJnMHfZ6qeFCboIeEdbaVkkc0CFpYhylykitvP+becpxKkYWj+Jb6yaCHn1YuZuGeZ4Juu1Rseh1TeNV2FvqtuHte+YnfHbzl2DQrRd5zb81+TfbbRex55ed+t0vQBeesn67X5KnOZBPtg66zju4ZQ53xd9pU1Pyrbn1Uj4z5zaAX57HCBG/y7vPqlS/rXJObLAb8evoXb98171Ssj+r2u3d/8n7QixmddIJfWz+ivAOsmWxDbx2g+9BEETRRBE0UQRNF0EQRNFEETRRBE+V+0L9//+v139svZ7R+RHkH+PXPv67/RnrrAN9coRezO91k3za6fkS3PznpIV+9nuzF9NfMfX1Ut9+9+5Pttxx1atgzhjrjbzWSxfRXq/nF+qgeGXOXPXSFGg6zKbutjZ7qTDYx+I/CrjUcZtOQCo6/3w5kzys/97vPBN02rNlrGKXrhqShPa/8xO8+uUILqwKzcMt96GkU2XHVvENy1SDoIif6DIqc5LI1X1qt0ENOtAuJW3NvOdTMwtxBD3G2d4bim+aFnKD7dfbuU/R4s9R8SQr60rOzsxV8jB5rf1TQTKf52i9oogiaKIImiqCJImiiCJqWhj+F6R702Z6rBdgZ5dinMEes0Fv/x9Fp669z+BM9Glwot+WoMJ0DZR/+ARuSckGTrffaL+i+1ncRdfYYMQTd3Xqvam7r6KCtSXQ1YIVWM/3YcjTmLWis0kFPGsd0A05SOuiLONioetCwiaCJImiiCJpdhn9edOHDp89fRo8BmrFCE0XQRBE0UQRNFEETRdBEETRRBE0UQRNF0EQRNFEETRRBE0XQRPk4egD5/v35u9dffvvHP6NGcgY+D93RIuXXZN2JLUcvKzW/+12eJuguHulV0z0ImiiCbu/xpdci3ZygiSJoogiaKIImiqDbe/yhiccrzQmaKILu4pGl1/Lcg6B7We9VzZ34cFJ3Pm13JEETxZaDKIImiqCJImiiCJoogiaKoIkiaKIImiiCJoqgiSJoogiaKIImiqCJImiiCJoogibKfywkux+8x4ZcAAAAAElFTkSuQmCC",
};
const sources = ["Release notes", "Manual", "Benchmarks"].map((label, i) => ({
  label,
  url: "https://example.org/docs/" + i,
}));
function story(title: string, layout: string, items: object[], links: typeof sources = []): Story {
  return {
    args: {
      entries: [
        {
          position: 1,
          seq: 1,
          kind: "assistant",
          text: "I compared the options for recording interviews offline.",
        },
        {
          position: 2,
          seq: 2,
          kind: "figure",
          text: JSON.stringify({ version: 2, type: "cards", title, layout, items, sources: links }),
        },
      ],
    },
  };
}
const recorder = {
  title: "Field Recorder",
  description: "Mark key moments during an interview and export each clip separately.",
  thumbnail,
  links: sources.slice(0, 1),
};
const models = ["Pocket", "Studio", "Archive"].map((title, i) => ({
  title,
  headline: ["1 GB", "3 GB", "6 GB"][i],
  metadata: ["Memory required"],
  facts: [
    { label: "Best for", value: ["Quick notes", "Interviews", "Long sessions"][i] },
    { label: "Languages", value: ["English", "12 languages", "48 languages"][i] },
  ],
  links: sources.slice(1),
}));
export const ReleaseSupport = story("Desktop release", "list", [
  {
    ...recorder,
    title: "Field Recorder 2.1",
    badge: "Supported",
    facts: [
      { label: "Platforms", value: "macOS and Linux" },
      { label: "Released", value: "12 November 2026" },
    ],
  },
]);
export const RecommendationList = story("Recording apps", "list", [
  recorder,
  {
    title: "Tape Deck",
    thumbnail,
    description: "Record two microphones on separate tracks for editing.",
  },
  { title: "Sound Log", description: "Search a local archive by speaker and date." },
]);
export const ModelComparison: Story = {
  ...story("Transcription models", "compare", models),
  async play({ canvas }) {
    await expect(canvas.getAllByRole("heading", { level: 3 })).toHaveLength(3);
  },
};
export const ProductProfile = story(
  "Best for field interviews",
  "profile",
  [
    {
      ...recorder,
      links: [],
      headline: "8 hours",
      metadata: ["Battery life", "Offline", "Free"],
      facts: [
        { label: "Strength", value: "Runs without a network connection." },
        { label: "Limitation", value: "Exports only WAV files." },
      ],
    },
  ],
  sources,
);
export const MissingThumbnail = story("Recorder", "auto", [
  { title: "Sound Log", description: "Index interviews by speaker." },
]);
export const CardsLongCJK = story(
  "離線語音辨識模型比較",
  "auto",
  models.slice(0, 2).map((m, i) => ({
    ...m,
    title: ["輕量型隨身語音辨識模型", "多語言訪談逐字稿整理工具"][i],
    description: "在沒有網路連線的情況下，仍然可以將錄音轉換成文字。".repeat(3),
  })),
);
export const SourceDisclosure: Story = {
  ...story(
    "Offline transcription",
    "list",
    [{ title: "Pocket", description: "The smallest model fits on a phone." }],
    sources,
  ),
  async play({ canvas }) {
    const toggle = canvas.getByText("+2");
    toggle.focus();
    await userEvent.keyboard("{Enter}");
    await expect(canvas.getByRole("link", { name: "Manual" })).toBeVisible();
    await userEvent.click(toggle);
    await expect(canvas.queryByRole("link", { name: "Manual" })).toBeNull();
  },
};
