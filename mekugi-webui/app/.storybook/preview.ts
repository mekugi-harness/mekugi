import "@fontsource-variable/ibm-plex-sans";
import "@fontsource-variable/jetbrains-mono";
import "../src/app.css";
import type { Preview } from "@storybook/svelte-vite";
import Frame from "./Frame.svelte";
import { themes } from "../src/lib/theme.svelte";
import { palettes } from "../src/lib/preferences.svelte";

export default {
  parameters: {
    layout: "fullscreen",
    backgrounds: { disable: true },
    viewport: {
      options: {
        phone: { name: "Phone", styles: { width: "390px", height: "844px" } },
        tablet: { name: "Tablet", styles: { width: "768px", height: "1024px" } },
        desktop: { name: "Desktop", styles: { width: "1280px", height: "800px" } },
      },
    },
  },
  globalTypes: {
    theme: { toolbar: { icon: "contrast", items: [...themes], dynamicTitle: true } },
    palette: { toolbar: { icon: "paintbrush", items: [...palettes], dynamicTitle: true } },
  },
  initialGlobals: { theme: "dark", palette: "sumi" },
  decorators: [
    (_, { globals }) => ({
      Component: Frame,
      props: { theme: globals.theme, palette: globals.palette },
    }),
  ],
} satisfies Preview;
