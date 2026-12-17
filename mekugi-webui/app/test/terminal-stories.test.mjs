import { createHash } from "node:crypto";
import { readFile, readdir } from "node:fs/promises";
import { expect, test } from "bun:test";

const pictures = new URL("../stories/terminal/", import.meta.url);
const snapshots = new URL(
  "../../../mekugi-tui/apps/mekugi/internal/launch/testdata/snapshots/",
  import.meta.url,
);

for (const file of (await readdir(pictures)).filter(
  (entry) => entry.startsWith("shell-") && entry.endsWith(".json"),
)) {
  test("terminal story frame matches the reviewed snapshot: " + file, async () => {
    const asset = await Bun.file(new URL(file, pictures)).json();
    const baseline = await readFile(new URL(asset.snapshot, snapshots));
    expect(asset.snapshotHash).toBe(createHash("sha256").update(baseline).digest("hex"));
  });
}

test("the renderer catalog covers every current TUI baseline", async () => {
  const root = new URL("../../../", import.meta.url);
  const tree = new Bun.Glob("mekugi-tui/**/testdata/snapshots/*.txt");
  const wanted = new Set(await Array.fromAsync(tree.scan({ cwd: root.pathname })));
  const catalog = await Bun.file(new URL("catalog.json", pictures)).json();
  const frames = catalog.flatMap((group) => group.frames);
  expect(new Set(frames.map((frame) => frame.source))).toEqual(wanted);
  const hashes = new Map(
    await Promise.all(
      [...wanted].map(async (path) => [
        path,
        createHash("sha256")
          .update(await readFile(new URL(path, root)))
          .digest("hex"),
      ]),
    ),
  );
  for (const frame of frames) {
    expect(frame.snapshotHash).toBe(hashes.get(frame.source));
    expect(frame.rows.length).toBeGreaterThan(0);
    expect(frame.columns).toBeGreaterThan(0);
  }
});
