import { readdir } from "node:fs/promises";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";

const root = fileURLToPath(new URL("../../../../", import.meta.url));
const out = process.argv[3] ?? fileURLToPath(new URL("./catalog.json", import.meta.url));
const snapshotGlob = new Bun.Glob("mekugi-tui/**/testdata/snapshots/*.txt");
const paths = new Set(await Array.fromAsync(snapshotGlob.scan({ cwd: root })));
const groups = [
  ["session", "Session and shell", "apps/mekugi/"],
  ["activity", "Transcript and agent activity", ["modules/activity/", "libraries/figureview/"]],
  ["changes", "Saved changes", "modules/changehistory/"],
  ["conversation", "Conversation input", "modules/conversation/"],
  ["live", "Live preview", "modules/livepreview/"],
  ["diff", "Diff styling", "libraries/diffrender/"],
  ["terminal", "Terminal text and layout", "libraries/terminalui/"],
];
const input = process.argv[2];
if (!input) throw Error("Pass the directory of frames exported by the terminal snapshot tests.");
const loaded = [];
for (const name of (await readdir(input)).toSorted()) {
  if (!/^[0-9a-f]{64}\.json$/.test(name)) throw Error("Unexpected terminal frame file: " + name);
  const frame = await Bun.file(join(input, name)).json();
  if (!paths.has(frame.source)) throw Error("Unknown terminal baseline: " + frame.source);
  const source = await Bun.file(join(root, frame.source)).bytes();
  const hash = createHash("sha256").update(source).digest("hex");
  if (frame.snapshotHash !== hash) throw Error("Stale terminal frame: " + frame.source);
  loaded.push(frame);
}
const seen = new Map();
for (const frame of loaded) {
  const siblings = seen.get(frame.source) ?? [];
  const duplicate = siblings.some(
    (old) =>
      old.columns === frame.columns && JSON.stringify(old.rows) === JSON.stringify(frame.rows),
  );
  if (!duplicate) siblings.push(frame);
  seen.set(frame.source, siblings);
}
const missing = [...paths].filter((source) => !seen.has(source));
if (missing.length) throw Error("Missing terminal frames:\n" + missing.join("\n"));
const catalog = groups.map(([id, title, prefix]) => {
  const prefixes = Array.isArray(prefix) ? prefix : [prefix];
  const candidates = [...seen].filter(([source]) =>
    prefixes.some((entry) => source.startsWith("mekugi-tui/" + entry)),
  );
  const frames = candidates
    .toSorted(([a], [b]) => a.localeCompare(b))
    .flatMap(([source, variants]) => {
      const name = basename(source, ".txt");
      const theme = /(?:^|-)light(?:$|-)/.test(name) ? "light" : "dark";
      return variants.map((frame, index) => ({
        id: index ? name + "--" + (index + 1) : name,
        theme,
        ...frame,
      }));
    });
  if (new Set(frames.map((frame) => frame.id)).size !== frames.length)
    throw Error("Terminal frame IDs clash in " + title);
  return { id, title, frames };
});
const frames = catalog.flatMap((group) => group.frames);
if (new Set(frames.map((frame) => frame.source)).size !== paths.size)
  throw Error("Terminal coverage groups do not own all observed frames.");
await Bun.write(out, JSON.stringify(catalog, null, 2) + "\n");
const formatting = Bun.spawnSync([process.execPath, "fmt", out], {
  cwd: join(root, "mekugi-webui", "app"),
  stdout: "ignore",
  stderr: "inherit",
});
if (formatting.exitCode) throw Error("Could not format the generated catalog.");
console.log(
  "Exported " +
    frames.length +
    " real terminal frames covering " +
    paths.size +
    " baselines across " +
    catalog.length +
    " groups.",
);
