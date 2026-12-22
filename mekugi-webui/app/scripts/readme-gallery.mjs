import { createHash } from "node:crypto";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const app = fileURLToPath(new URL("../", import.meta.url));
const root = resolve(app, "../..");
const galleryDir = join(root, "docs/assets/gallery");
const manifestPath = join(galleryDir, "manifest.json");
const visualsPath = join(app, "test/storybook-visuals.json");
const catalogPath = join(app, "stories/terminal/catalog.json");
const imagePreviewPath = join(app, "stories/terminal/image-preview.json");

const shots = [
  {
    name: "tui-agents",
    kind: "terminal-catalog",
    area: "session",
    fixture: "direct-native-expanded-140",
    url: "/iframe.html?id=terminal-renderer-gallery--session-and-shell&viewMode=story&embed=true&globals=theme:dark&args=fixture:direct-native-expanded-140",
    selector: '[aria-label="TUI"] > div',
    viewport: { width: 1280, height: 900 },
  },
  {
    name: "tui-hidpi-images",
    kind: "terminal-image",
    frameId: "native-hidpi",
    url: "/iframe.html?id=terminal-image-previews--native-hi-dpi&viewMode=story&embed=true&globals=theme:dark",
    selector: '[aria-label="HiDPI Kitty preview"] > div',
    viewport: { width: 1280, height: 900 },
  },
  {
    name: "webui-machines",
    kind: "webui-story",
    storyId: "coverage-machine-workbench--all-machines",
    url: "/iframe.html?id=coverage-machine-workbench--all-machines&viewMode=story&embed=true&globals=theme:dark",
    selector: null,
    viewport: { width: 960, height: 560 },
  },
  {
    name: "webui-profiles",
    kind: "webui-story",
    storyId: "workspace-new-thread--profile-draft",
    url: "/iframe.html?id=workspace-new-thread--profile-draft&viewMode=story&embed=true&globals=theme:dark",
    selector: null,
    viewport: { width: 960, height: 560 },
  },
  {
    name: "webui-figures",
    kind: "webui-story",
    storyId: "visualizations-reports--benchmark-result-report",
    url: "/iframe.html?id=visualizations-reports--benchmark-result-report&viewMode=story&embed=true&globals=theme:dark",
    selector: null,
    fullPage: true,
    viewport: { width: 960, height: 560 },
  },
  {
    name: "webui-changes",
    kind: "webui-story",
    storyId: "coverage-saved-changes--multiple-files",
    url: "/iframe.html?id=coverage-saved-changes--multiple-files&viewMode=story&embed=true&globals=theme:dark",
    selector: null,
    viewport: { width: 960, height: 560 },
  },
];

function sha256(value) {
  return createHash("sha256").update(value).digest("hex");
}

async function computeSourceHashes() {
  const [visuals, catalog, imagePreview] = await Promise.all([
    Bun.file(visualsPath).json(),
    Bun.file(catalogPath).json(),
    Bun.file(imagePreviewPath).json(),
  ]);
  const hashes = {};
  for (const shot of shots) {
    if (shot.kind === "webui-story") {
      const inputs = visuals?.snapshots?.[shot.storyId]?.inputs;
      if (!inputs) throw Error("Missing storybook-visuals.json inputs for " + shot.storyId);
      hashes[shot.name] = sha256(JSON.stringify({ storyId: shot.storyId, inputs, viewport: shot.viewport, fullPage: Boolean(shot.fullPage) }));
    } else if (shot.kind === "terminal-catalog") {
      const group = catalog.find((entry) => entry.id === shot.area);
      const frame = group?.frames?.find((entry) => entry.id === shot.fixture);
      if (!frame) throw Error("Missing terminal catalog frame " + shot.area + "/" + shot.fixture);
      hashes[shot.name] = sha256(JSON.stringify({ area: shot.area, frame }));
    } else if (shot.kind === "terminal-image") {
      const frame = imagePreview?.frames?.find((entry) => entry.id === shot.frameId);
      if (!frame) throw Error("Missing terminal image frame " + shot.frameId);
      hashes[shot.name] = sha256(JSON.stringify({ frame }));
    }
  }
  return hashes;
}

async function check() {
  const file = Bun.file(manifestPath);
  if (!(await file.exists())) {
    throw Error("Missing docs/assets/gallery/manifest.json. Run just readme-gallery update.");
  }
  const manifest = await file.json();
  const expectedSources = await computeSourceHashes();
  const stale = [];
  for (const shot of shots) {
    const entry = manifest.shots?.[shot.name];
    const assetPath = join(galleryDir, shot.name + ".webp");
    if (!entry || entry.source !== expectedSources[shot.name]) {
      stale.push(shot.name + " (source changed)");
      continue;
    }
    const asset = Bun.file(assetPath);
    if (!(await asset.exists())) {
      stale.push(shot.name + " (missing webp)");
      continue;
    }
    const digest = sha256(await asset.bytes());
    if (entry.webp !== digest) {
      stale.push(shot.name + " (webp digest mismatch)");
    }
  }
  if (stale.length) {
    throw Error(
      "Stale README gallery screenshots: " +
        stale.join(", ") +
        ". Run 'just readme-gallery update' and stage docs/assets/gallery/.",
    );
  }
  console.log("Verified " + shots.length + " README gallery screenshots against current stories.");
}

async function update() {
  const sources = await computeSourceHashes();
  const tmp = await mkdtemp(join(tmpdir(), "mekugi-readme-gallery-"));
  const book = join(tmp, "book");
  const pngDir = join(tmp, "png");
  let server;
  let browser;
  try {
    await mkdir(pngDir, { recursive: true });
    await mkdir(galleryDir, { recursive: true });
    const build = Bun.spawn(["bun", "run", "build:storybook", "--output-dir", book], {
      cwd: app,
      env: { ...process.env, STORYBOOK_DISABLE_TELEMETRY: "1", CI: "true" },
      stdout: "inherit",
      stderr: "inherit",
    });
    if ((await build.exited) !== 0) throw Error("Could not build Storybook for README gallery");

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
    const { chromium } = await import("playwright");
    browser = await chromium.launch({ channel: "chromium" });
    const origin = server.url.origin;
    const manifestShots = {};

    for (const shot of shots) {
      const context = await browser.newContext({
        viewport: shot.viewport,
        deviceScaleFactor: 2,
        reducedMotion: "reduce",
        timezoneId: "UTC",
        locale: "en-US",
      });
      try {
        const page = await context.newPage();
        await page.route("**/*", (route) =>
          new URL(route.request().url()).origin === origin ? route.continue() : route.abort(),
        );
        const now = new Date("2026-12-22T12:00:00Z");
        await page.clock.install({ time: new Date(Number(now) - 2000) });
        await page.clock.pauseAt(now);
        await page.goto(origin + shot.url, { waitUntil: "load", timeout: 25000 });
        await page.locator("body.sb-show-main").waitFor({ state: "attached", timeout: 12000 });
        await page.addStyleTag({
          content: "*, *::before, *::after { animation: none !important; transition: none !important; }",
        });
        await page.waitForFunction(() => document.fonts.ready, null, { timeout: 12000 });
        await page.clock.runFor(600);
        if (shot.kind !== "webui-story") {
          const deadline = performance.now() + 10000;
          for (;;) {
            const ready = await page.evaluate(() => {
              const outEl = document.querySelector('[aria-label="Terminal frame output"]');
              const rows = document.querySelector(".xterm-rows");
              return Boolean(outEl?.textContent?.trim() && rows?.innerText?.trim());
            });
            if (ready || performance.now() >= deadline) break;
            await page.clock.runFor(50);
          }
          await page.clock.runFor(250);
        }
        const pngPath = join(pngDir, shot.name + ".png");
        const webpPath = join(galleryDir, shot.name + ".webp");
        if (shot.selector) {
          await page.locator(shot.selector).first().screenshot({
            path: pngPath,
            animations: "disabled",
            caret: "hide",
          });
        } else {
          await page.screenshot({
            path: pngPath,
            animations: "disabled",
            caret: "hide",
            fullPage: Boolean(shot.fullPage),
          });
        }
        const conv = Bun.spawn(["cwebp", "-quiet", "-q", "90", pngPath, "-o", webpPath]);
        if ((await conv.exited) !== 0) throw Error("cwebp failed for " + shot.name);
        const bytes = await Bun.file(webpPath).bytes();
        manifestShots[shot.name] = {
          file: shot.name + ".webp",
          source: sources[shot.name],
          webp: sha256(bytes),
        };
      } finally {
        await context.close();
      }
    }
    await Bun.write(manifestPath, JSON.stringify({ shots: manifestShots }, null, 2) + "\n");
    console.log("Updated " + shots.length + " README gallery screenshots and manifest.");
  } finally {
    await browser?.close();
    await server?.stop(true);
    await rm(tmp, { recursive: true, force: true });
  }
}

const mode = process.argv[2] ?? "check";
if (mode === "check") {
  await check();
} else if (mode === "update") {
  await update();
} else {
  throw Error("Use check or update");
}
