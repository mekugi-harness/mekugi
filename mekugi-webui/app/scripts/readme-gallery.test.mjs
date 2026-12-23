import { expect, test } from "bun:test";
import { staleGalleryShots } from "./readme-gallery.mjs";

const allNames = [
  "tui-agents",
  "tui-hidpi-images",
  "webui-machines",
  "webui-profiles",
  "webui-figures",
  "webui-changes",
];

function currentFixture() {
  const expectedSources = Object.fromEntries(allNames.map((name) => [name, `src-${name}`]));
  const actualDigests = new Map(allNames.map((name) => [name, `webp-${name}`]));
  const manifest = {
    shots: Object.fromEntries(
      allNames.map((name) => [
        name,
        { file: `${name}.webp`, source: `src-${name}`, webp: `webp-${name}` },
      ]),
    ),
  };
  return { manifest, expectedSources, actualDigests };
}

test("unchanged README gallery shots are skipped during incremental updates", () => {
  const { manifest, expectedSources, actualDigests } = currentFixture();
  expect(staleGalleryShots(manifest, expectedSources, actualDigests)).toEqual([]);

  expectedSources["webui-figures"] = "src-webui-figures-v2";
  const stale = staleGalleryShots(manifest, expectedSources, actualDigests);
  expect(stale.map(({ shot, reason }) => [shot.name, reason])).toEqual([
    ["webui-figures", "source changed"],
  ]);
});

test("missing or mismatched webp files are flagged for recapture", () => {
  const { manifest, expectedSources, actualDigests } = currentFixture();
  actualDigests.delete("tui-agents");
  actualDigests.set("webui-changes", "webp-different");
  const stale = staleGalleryShots(manifest, expectedSources, actualDigests);
  expect(stale.map(({ shot, reason }) => [shot.name, reason])).toEqual([
    ["tui-agents", "missing webp"],
    ["webui-changes", "webp digest mismatch"],
  ]);
});
