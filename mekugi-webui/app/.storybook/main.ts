import type { StorybookConfig } from "@storybook/svelte-vite";

export default {
  framework: "@storybook/svelte-vite",
  stories: ["../stories/**/*.stories.ts"],
  addons: ["@storybook/addon-vitest", "@storybook/addon-mcp"],
} satisfies StorybookConfig;
