import "@fontsource-variable/ibm-plex-sans";
import "@fontsource-variable/jetbrains-mono";
import "./app.css";
import { mount } from "svelte";
import App from "./App.svelte";
import { preferences } from "./lib/preferences.svelte";
import { installGeminiExtensionBridge } from "./lib/gemini-extension-bridge";
import { appearance } from "./lib/theme.svelte";

// Set the effective appearance and chroma palette before the first render.
appearance.apply();
preferences.apply();
installGeminiExtensionBridge();
mount(App, { target: document.getElementById("app")! });
