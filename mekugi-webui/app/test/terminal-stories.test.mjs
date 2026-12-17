import { createHash } from "node:crypto";
import { readFile, readdir } from "node:fs/promises";
import { expect, test } from "bun:test";

const pictures = new URL("../stories/terminal/", import.meta.url);
const snapshots = new URL(
  "../../../mekugi-tui/apps/mekugi/internal/launch/testdata/snapshots/",
  import.meta.url,
);

for (const file of (await readdir(pictures)).filter((entry) => entry.endsWith(".json"))) {
  test("terminal story frame matches the reviewed snapshot: " + file, async () => {
    const asset = await Bun.file(new URL(file, pictures)).json();
    const baseline = await readFile(new URL(asset.snapshot, snapshots));
    expect(asset.snapshotHash).toBe(createHash("sha256").update(baseline).digest("hex"));
  });
}
