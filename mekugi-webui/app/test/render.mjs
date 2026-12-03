import { svelte } from "@sveltejs/vite-plugin-svelte";
import { fileURLToPath, URL } from "node:url";
import { createServer } from "vite";

let sharedPromise;

// Render with the same Svelte runtime instance that compiled components import.
// Share one SSR Vite server across test files so Svelte/Lucide/Bits-UI modules
// are transformed once per test run instead of once per file.
export async function renderModules() {
  if (!sharedPromise) {
    sharedPromise = (async () => {
      const server = await createServer({
        configFile: false,
        plugins: [svelte()],
        resolve: {
          alias: {
            $lib: fileURLToPath(new URL("../src/lib", import.meta.url)),
            "@codex-protocol": fileURLToPath(
              new URL("../../../codex-rs/app-server-protocol/schema/typescript", import.meta.url),
            ),
          },
        },
        optimizeDeps: { noDiscovery: true },
        server: { middlewareMode: true, hmr: false, watch: null },
      });
      const load = (id) => server.ssrLoadModule(id);
      const { render } = await load("svelte/server");
      process.once("beforeExit", () => {
        void server.close();
      });
      return { load, render };
    })();
  }
  return sharedPromise;
}
