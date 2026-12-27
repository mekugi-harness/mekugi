import { join, resolve, sep } from "node:path";
import { chromium } from "playwright";

const destination = process.argv[2];
if (!destination) throw Error("Pass a directory for the composer previews");
const book = resolve("storybook-static");
const origin = "https://storybook.test";
const browser = await chromium.launch();
try {
  const page = await browser.newPage({ deviceScaleFactor: 2, reducedMotion: "reduce" });
  page.setDefaultTimeout(10000);
  await page.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    const path = resolve(book, "." + decodeURIComponent(url.pathname));
    if (url.origin !== origin || !path.startsWith(book + sep)) return route.abort();
    if (!(await Bun.file(path).exists())) return route.fulfill({ status: 404 });
    return route.fulfill({ path });
  });

  const form = page.locator('form[data-slot="prompt-input"]');
  for (const viewport of [1280, 390]) {
    await page.setViewportSize({ width: viewport, height: viewport === 390 ? 844 : 800 });
    for (const theme of ["dark", "light"]) {
      for (const state of ["ready", "starting-agy", "listening", "partial", "editing"]) {
        const id = "composer-dictation--" + state;
        const path = join(destination, viewport + "-" + theme + "-" + state + ".png");
        await page.goto(
          origin + "/iframe.html?embed=true&viewMode=story&id=" + id + "&globals=theme:" + theme,
        );
        const buttons =
          state === "ready"
            ? ["Dictate"]
            : ["Cancel dictation", "Stop dictation", "Send dictation"];
        for (const name of buttons) {
          await form.getByRole("button", { name, exact: true }).locator("svg").waitFor();
        }

        // fonts.ready also resolves when the web font failed and Chromium used a fallback.
        const samples = [state === "ready" ? form.getByRole("textbox") : form.getByRole("timer")];
        if (state === "starting-agy") samples.push(form.getByText("Starting AGY server…"));
        if (state === "partial") samples.push(form.locator(".partial"));
        if (state === "editing") samples.push(form.getByRole("textbox"));
        for (const sample of samples) {
          await sample.waitFor();
          await sample.evaluate(async (node) => {
            const { fontFamily, fontWeight, fontSize } = getComputedStyle(node);
            const family = '"IBM Plex Sans Variable"';
            if (!fontFamily.startsWith(family)) throw Error("Unexpected font: " + fontFamily);
            const font = [fontWeight, fontSize, family].join(" ");
            const faces = await document.fonts
              .load(font, node.innerText || "Message")
              .catch((cause) => {
                throw Error("Could not load " + font, { cause });
              });
            if (!faces.length) throw Error("Missing " + family);
            await document.fonts.ready;
          });
        }

        const clip = await form.evaluate((node) => {
          const { x, y, right, bottom, width, height } = node.getBoundingClientRect();
          if (
            x < 0 ||
            y < 0 ||
            right > innerWidth ||
            bottom > innerHeight ||
            node.scrollWidth > node.clientWidth
          )
            throw Error("Composer overflows");
          const pad = Math.min(16, x, innerWidth - right);
          const margin = Math.min(6, y, innerHeight - bottom);
          return { x: x - pad, y: y - margin, width: width + 2 * pad, height: height + 2 * margin };
        });
        await page.screenshot({ path, clip, animations: "disabled" });
        console.log(path);
      }
    }
  }
} finally {
  await browser.close();
}
