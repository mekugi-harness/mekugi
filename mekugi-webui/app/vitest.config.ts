import { storybookTest } from "@storybook/addon-vitest/vitest-plugin";
import { playwright } from "@vitest/browser-playwright";
import { defineConfig, mergeConfig } from "vitest/config";
import viteConfig from "./vite.config.ts";

export default mergeConfig(
  viteConfig,
  defineConfig({
    plugins: [storybookTest()],
    optimizeDeps: { exclude: ["@lucide/svelte"] },
    test: {
      name: "storybook",
      browser: {
        enabled: true,
        headless: true,
        provider: playwright({ launchOptions: { channel: "chromium" } }),
        instances: [
          { browser: "chromium" },
          { browser: "chromium", name: "story-matrix", include: ["test/story-matrix.ts"] },
        ],
      },
    },
  }),
);
