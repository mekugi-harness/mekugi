import { svelte } from "@sveltejs/vite-plugin-svelte";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vite";
import { fileURLToPath, URL } from "node:url";

// The Go host embeds ../dist. Browser connections go directly to selected connectors.
export default defineConfig({
  plugins: [tailwindcss(), svelte()],
  resolve: {
    alias: {
      $lib: fileURLToPath(new URL("./src/lib", import.meta.url)),
      "@codex-protocol": fileURLToPath(
        new URL("../../codex-rs/app-server-protocol/schema/typescript", import.meta.url),
      ),
    },
  },
  server: {
    proxy: {
      "/api/machines": process.env.MEKUGI_WEB_API ?? "http://127.0.0.1:7777",
      "/api/threads/state": process.env.MEKUGI_WEB_API ?? "http://127.0.0.1:7777",
    },
  },
  // Syntax grammars are separate chunks loaded on first use; the largest (C++)
  // is about 800 kB.
  build: {
    outDir: "../dist/app",
    emptyOutDir: true,
    chunkSizeWarningLimit: 1000,
    // The asset host's CSP allows only same-origin fonts, so small font subsets
    // must stay files rather than data: URLs. Other assets keep the default limit.
    assetsInlineLimit: (file) => (/\.(woff2?|ttf|otf)$/.test(file) ? false : undefined),
  },
});
