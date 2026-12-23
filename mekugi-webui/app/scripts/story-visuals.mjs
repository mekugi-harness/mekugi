import { createHash } from "node:crypto";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const app = fileURLToPath(new URL("../", import.meta.url));
const root = resolve(app, "../..");
const baseline = join(app, "test/storybook-visuals.json");
const visualInputs = [
  "mekugi-webui/app/{.storybook,src,public,stories}/**/*",
  "mekugi-webui/app/{package.json,bun.lock,tsconfig.json,vite.config.ts,svelte.config.js}",
  "mekugi-webui/app/scripts/story-visuals.mjs",
  "codex-rs/app-server-protocol/schema/typescript/**/*",
];
const cases = {
  desktop: { width: 1280, height: 800, theme: "dark" },
  phone: { width: 390, height: 844, theme: "light" },
};

export async function visualSources() {
  const scan = { cwd: root, dot: true };
  const names = new Set();
  for (const pattern of visualInputs) {
    for await (const name of new Bun.Glob(pattern).scan(scan)) {
      if (name !== "mekugi-webui/app/stories/terminal/collect.mjs") names.add(name);
    }
  }
  if (!names.size) throw Error("No Storybook source files found");
  const files = new Map();
  const hash = createHash("sha256");
  for (const name of [...names].toSorted()) {
    const contents = await Bun.file(join(root, name)).bytes();
    const digest = createHash("sha256").update(contents).digest();
    hash.update(name).update("\0").update(digest);
    files.set(join(root, name), digest.toString("hex"));
  }
  return { source: hash.digest("hex"), files };
}

function fingerprint(value) {
  return createHash("sha256").update(JSON.stringify(value)).digest("hex");
}

// Use Vite's resolved imports, including lazy modules, aliases and Svelte
// transforms. Keep absolute build paths out of the checked-in fingerprints.
export function storyInputs(files, graph, entries, ids, styles) {
  const shared = [...files.keys()].filter(
    (path) =>
      path.endsWith(".css") ||
      (path.startsWith(app) &&
        !path.startsWith(join(app, "stories") + sep) &&
        !path.startsWith(join(app, "src") + sep)),
  );
  function dependencies(entry) {
    const start = resolve(app, entry);
    if (!files.has(start) || !graph[start]?.length)
      throw Error("Missing Storybook imports for " + entry);
    const seen = new Set([start]);
    const paths = new Set();
    for (const id of seen) {
      const path = id.split("?")[0];
      if (files.has(path)) paths.add(path);
      if (!graph[id]) throw Error("Incomplete Storybook graph at " + id);
      for (const child of graph[id]) seen.add(child);
    }
    return [...paths];
  }
  const digest = (paths) =>
    fingerprint(paths.toSorted().map((path) => [path.slice(root.length), files.get(path)]));
  const global = fingerprint([
    styles,
    digest([...shared, ...dependencies(".storybook/preview.ts")]),
  ]);
  const modules = new Map();
  return Object.fromEntries(
    ids.map((id) => {
      const entry = entries[id];
      const path = entry.importPath;
      if (!modules.has(path)) modules.set(path, digest(dependencies(path)));
      return [id, fingerprint([global, modules.get(path), entry])];
    }),
  );
}

function complete(snapshot) {
  return Object.keys(cases).every((layout) => /^[0-9a-f]{64}$/.test(snapshot?.[layout]));
}

export function needsCapture(previous, chromium, inputs, id) {
  const snapshot = previous?.snapshots?.[id];
  return previous?.chromium !== chromium || snapshot?.inputs !== inputs[id] || !complete(snapshot);
}

async function waitForPaint(page, paired) {
  const deadline = performance.now() + 12000;
  for (;;) {
    const pending = await page.evaluate((needsTerminal) => {
      // Vite preloads Shiki's JS engine when a story requests highlighting.
      // The grammar and the resulting token spans arrive asynchronously.
      if (
        document.querySelector('link[rel="modulepreload"][href*="/engine-javascript-"]') &&
        !document.querySelector('span[style*="--shiki-"]')
      )
        return "syntax highlighting";
      if (needsTerminal) {
        // TerminalFrame publishes the buffer on write. xterm paints it on a
        // later frame, with non-breaking spaces and different line endings.
        const output = document.querySelector('[aria-label="Terminal frame output"]');
        const rows = document.querySelector(".xterm-rows");
        if (
          !output?.textContent.trim() ||
          !rows?.checkVisibility({ opacityProperty: true, visibilityProperty: true }) ||
          rows.innerText.replace(/\s/g, "") !== output.textContent.replace(/\s/g, "")
        )
          return "terminal rows";
      }
    }, paired);
    if (!pending) return;
    if (performance.now() >= deadline) throw Error("Timed out waiting for " + pending);
    // A paused Playwright clock cannot deliver the next animation frame on its own.
    await page.clock.runFor(16);
  }
}

async function capture(browser, origin, { id, tags }, layout, destination) {
  const { width, height, theme } = cases[layout];
  const context = await browser.newContext({
    viewport: { width, height },
    deviceScaleFactor: 1,
    reducedMotion: "reduce",
    timezoneId: "UTC",
    locale: "en-US",
  });
  try {
    const page = await context.newPage();
    await page.route("**/*", (route) => {
      return new URL(route.request().url()).origin === origin ? route.continue() : route.abort();
    });
    const now = new Date("2026-12-17T12:00:00Z");
    await page.clock.install({ time: new Date(Number(now) - 2000) });
    await page.clock.pauseAt(now);
    // Storybook embed mode mounts the authored state without replaying the interactive play test.
    await page.goto(
      origin + "/iframe.html?id=" + id + "&viewMode=story&embed=true&globals=theme:" + theme,
      {
        waitUntil: "load",
        timeout: 25000,
      },
    );
    await page.locator("body.sb-show-main").waitFor({ state: "attached", timeout: 12000 });
    await page.addStyleTag({
      content:
        "*, *::before, *::after { animation: none !important; transition: none !important; }",
    });
    await page.waitForFunction(() => document.fonts.ready, null, { timeout: 12000 });
    await page.clock.runFor(600);
    const paired = tags?.includes("paired");
    await waitForPaint(page, paired);
    const png = await page.screenshot({
      animations: "disabled",
      caret: "hide",
      fullPage: true,
      // Chromium can briefly shrink the page while capturing overflow.
      // Keep that resize from disposing the painted xterm under a paused clock.
      style: paired ? `body { min-width: ${width}px !important }` : undefined,
    });
    await Bun.write(join(destination, id + "--" + layout + ".png"), png);
    return createHash("sha256").update(png).digest("hex");
  } catch (error) {
    throw Error("Could not render " + id + " (" + layout + ")", { cause: error });
  } finally {
    await context.close();
  }
}

async function render(files, destination, previous, { onBook } = {}) {
  const tmp = await mkdtemp(join(tmpdir(), "mekugi-story-visuals-"));
  let server;
  let browser;
  try {
    const book = join(tmp, "book");
    const build = Bun.spawn(["bun", "run", "build:storybook", "--output-dir", book], {
      cwd: app,
      env: {
        ...process.env,
        MEKUGI_STORY_GRAPH: "1",
        STORYBOOK_DISABLE_TELEMETRY: "1",
        CI: "true",
      },
      stdout: "inherit",
      stderr: "inherit",
    });
    if ((await build.exited) !== 0) throw Error("Could not build Storybook");
    const { entries } = await Bun.file(join(book, "index.json")).json();
    const result = await builtReview(book, entries);
    const graph = await Bun.file(join(book, "story-graph.json")).json();
    const inputs = storyInputs(files, graph, entries, result.ids, result.styles);
    if (!destination) return { ...result, inputs };
    const { chromium } = await import("playwright");
    server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      async fetch(request) {
        const path = new URL(request.url).pathname;
        const file = resolve(book, "." + decodeURIComponent(path));
        if (!file.startsWith(book + sep)) return new Response(null, { status: 404 });
        const body = Bun.file(file);
        return (await body.exists()) ? new Response(body) : new Response(null, { status: 404 });
      },
    });
    browser = await chromium.launch({ channel: "chromium" });
    await mkdir(destination, { recursive: true });
    const origin = server.url.origin;
    let next = 0;
    const chromiumVersion = browser.version();
    const ids = [];
    const snapshots = {};
    for (const id of result.ids) {
      if (needsCapture(previous, chromiumVersion, inputs, id)) {
        ids.push(id);
        snapshots[id] = { inputs: inputs[id] };
      } else {
        snapshots[id] = previous.snapshots[id];
      }
    }
    await Promise.all(
      Array.from({ length: 4 }, async () => {
        while (next < ids.length) {
          const id = ids[next++];
          const story = entries[id];
          for (const layout of Object.keys(cases)) {
            snapshots[id][layout] = await capture(browser, origin, story, layout, destination);
          }
        }
      }),
    );
    console.log(`Captured ${ids.length} of ${result.ids.length} WebUI stories at both viewports.`);
    const output = { ...result, chromium: chromiumVersion, snapshots };
    if (onBook) await onBook(book, output);
    return output;
  } finally {
    await browser?.close();
    await server?.stop(true);
    await rm(tmp, { recursive: true, force: true });
  }
}

async function builtReview(book, entries) {
  const ids = Object.values(entries)
    .filter((entry) => entry.type === "story" && !entry.tags?.includes("tui-only"))
    .map((entry) => entry.id)
    .toSorted();
  if (!ids.length) throw Error("No WebUI stories found");
  const storyIndex = fingerprint(entries);
  const styles = {};
  const files = await Array.fromAsync(new Bun.Glob("**/*.css").scan({ cwd: book }));
  for (const file of files.toSorted()) {
    styles[file] = createHash("sha256")
      .update(await Bun.file(join(book, file)).bytes())
      .digest("hex");
  }
  if (!Object.keys(styles).length) throw Error("No Storybook stylesheets found");
  return { storyIndex, styles, ids };
}

if (import.meta.main) {
  const mode = process.argv[2] ?? "check";
  if (!["inputs", "check", "update"].includes(mode)) throw Error("Use inputs, check, or update");
  const extra = process.argv.slice(3).filter(Boolean);
  const withGallery = extra.includes("--with-gallery");
  const positional = extra.filter((arg) => arg !== "--with-gallery");
  const { source, files } = await visualSources();
  if (mode === "update") {
    if (!positional[0]) throw Error("Pass a directory for screenshots to review before staging.");
    const record = Bun.file(baseline);
    const previous = (await record.exists()) ? await record.json() : undefined;
    let written = false;
    const result = await render(files, resolve(positional[0]), previous, {
      onBook: withGallery
        ? async (book, rendered) => {
            await Bun.write(baseline, JSON.stringify({ source, ...rendered }, null, 2) + "\n");
            written = true;
            const { updateGallery } = await import("./readme-gallery.mjs");
            await updateGallery({ book });
          }
        : undefined,
    });
    if (!written) {
      await Bun.write(baseline, JSON.stringify({ source, ...result }, null, 2) + "\n");
    }
  } else {
    const expected = await Bun.file(baseline).json();
    if (expected.source !== source)
      throw Error(
        "Stale WebUI story inputs. Run just webui-story-visuals update <review-dir>, review the PNGs and stage test/storybook-visuals.json.",
      );
    if (mode === "check") {
      const actual = await render(files);
      if (expected.storyIndex !== actual.storyIndex)
        throw Error("Built Storybook index differs from the reviewed visual record.");
      if (JSON.stringify(expected.styles) !== JSON.stringify(actual.styles))
        throw Error("Built Storybook stylesheets differ from the reviewed visual record.");
      if (
        JSON.stringify(Object.keys(expected.snapshots)) !== JSON.stringify(actual.ids) ||
        actual.ids.some(
          (id) =>
            !complete(expected.snapshots[id]) ||
            expected.snapshots[id].inputs !== actual.inputs[id],
        )
      )
        throw Error("Storybook visual review does not cover the current authored stories.");
      console.log(
        "Verified the staged Storybook index, styles and review coverage for " +
          actual.ids.length +
          " WebUI stories.",
      );
    }
  }
}
