import { svelte } from "@sveltejs/vite-plugin-svelte";
import tailwindcss from "@tailwindcss/vite";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, URL } from "node:url";
import { defineConfig, type Plugin } from "vite";

const appDir = fileURLToPath(new URL(".", import.meta.url));

// Rewrite `import { Dialog } from "bits-ui"` to its direct submodule entry so
// Rolldown does not load and Svelte-compile ~270 unused bits-ui/runed modules.
function bitsUiSubpath(): Plugin {
  const bitsDir = path.join(appDir, "node_modules/bits-ui/dist/bits");
  const indexPath = path.join(bitsDir, "index.js");
  let exportMap: Map<string, { orig: string; target: string }> | undefined;

  function loadMap() {
    if (exportMap) return exportMap;
    exportMap = new Map();
    if (!existsSync(indexPath)) return exportMap;
    const source = readFileSync(indexPath, "utf8");
    for (const match of source.matchAll(/export\s*\{([^}]+)\}\s*from\s*"([^"]+)"/g)) {
      const target = path.resolve(bitsDir, match[2]);
      for (const raw of match[1].split(",")) {
        const part = raw.trim();
        if (!part) continue;
        const aliased = part.match(/^(\w+)\s+as\s+(\w+)$/);
        if (aliased) exportMap.set(aliased[2], { orig: aliased[1], target });
        else exportMap.set(part, { orig: part, target });
      }
    }
    return exportMap;
  }

  return {
    name: "bits-ui-subpath",
    buildStart() {
      loadMap();
    },
    transform(code, id) {
      if (!code.includes("bits-ui") || id.includes("node_modules/bits-ui")) return null;
      const map = loadMap();
      if (!map.size) return null;
      let changed = false;
      const rewritten = code.replace(
        /import\s*\{([^}]+)\}\s*from\s*["']bits-ui["']\s*;?/g,
        (full, specifiers: string) => {
          const lines: string[] = [];
          const fallback: string[] = [];
          for (const raw of specifiers.split(",")) {
            const spec = raw.trim();
            if (!spec) continue;
            if (spec.startsWith("type ")) return full;
            const parsed = spec.match(/^(\w+)(?:\s+as\s+(\w+))?$/);
            if (!parsed) return full;
            const entry = map.get(parsed[1]);
            if (!entry) {
              fallback.push(spec);
              continue;
            }
            const local = parsed[2] ?? parsed[1];
            lines.push(
              `import { ${entry.orig} as ${local} } from ${JSON.stringify(entry.target)};`,
            );
          }
          if (!lines.length) return full;
          if (fallback.length) lines.push(`import { ${fallback.join(", ")} } from "bits-ui";`);
          changed = true;
          return lines.join("\n");
        },
      );
      return changed ? { code: rewritten, map: null } : null;
    },
  };
}

// Resolve `shiki/langs/<lang>.mjs` directly to `@shikijs/langs/dist/<lang>.mjs`
// so Rolldown does not emit 0.04 kB re-export stub chunks for shared grammars.
function shikiDirectLangs(): Plugin {
  const langsDir = path.join(appDir, "node_modules/@shikijs/langs/dist");
  return {
    name: "shiki-direct-langs",
    enforce: "pre",
    resolveId(id) {
      const match = id.match(/^shiki\/langs\/([a-z0-9-]+)\.mjs$/);
      if (!match) return null;
      const target = path.join(langsDir, `${match[1]}.mjs`);
      return existsSync(target) ? target : null;
    },
  };
}

// The Go host embeds ../dist. Browser connections go directly to selected connectors.
export default defineConfig({
  plugins: [tailwindcss(), svelte(), bitsUiSubpath(), shikiDirectLangs()],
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
    chunkSizeWarningLimit: 850,
    // The asset host's CSP allows only same-origin fonts, so small font subsets
    // must stay files rather than data: URLs. Other assets keep the default limit.
    assetsInlineLimit: (file) => (/\.(woff2?|ttf|otf)$/.test(file) ? false : undefined),
    rolldownOptions: {
      output: {
        codeSplitting: {
          includeDependenciesRecursively: false,
          groups: [
            {
              name: "vendor-svelte",
              test: /node_modules\/svelte\//,
              priority: 30,
            },
            {
              name: "vendor-ui",
              test: /node_modules\/(bits-ui|runed|svelte-toolbelt|@floating-ui|tabbable)\//,
              priority: 25,
            },
            {
              name: "vendor-editor",
              test: /node_modules\/(prosemirror-|rope-sequence|orderedmap|w3c-keyname)/,
              priority: 20,
            },
            {
              name: "vendor-markdown",
              test: /node_modules\/(markdown-it|entities|mdurl|linkify-it|uc\.micro|punycode\.js)\//,
              priority: 15,
            },
          ],
        },
      },
    },
  },
});
