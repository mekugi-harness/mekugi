import type { StorybookConfig } from "@storybook/svelte-vite";

export default {
  viteFinal(config) {
    if (process.env.MEKUGI_STORY_GRAPH) {
      config.plugins ??= [];
      config.plugins.push({
        name: "mekugi-story-graph",
        generateBundle() {
          const graph: Record<string, string[]> = {};
          for (const id of this.getModuleIds()) {
            const info = this.getModuleInfo(id)!;
            graph[id] = [...info.importedIds, ...info.dynamicallyImportedIds];
          }
          this.emitFile({
            type: "asset",
            fileName: "story-graph.json",
            source: JSON.stringify(graph),
          });
        },
      });
    }
    return config;
  },
  staticDirs: [{ from: "../node_modules/dejavu-fonts-ttf/LICENSE", to: "/DejaVu-LICENSE.txt" }],
  framework: "@storybook/svelte-vite",
  stories: ["../stories/**/*.stories.ts"],
  addons: ["@storybook/addon-vitest", "@storybook/addon-mcp"],
} satisfies StorybookConfig;
