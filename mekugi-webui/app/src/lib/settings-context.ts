import { createContext } from "svelte";
import type { Machine } from "./hub.svelte";

export type SettingsPage = "Appearance" | "Conversation" | "Shortcuts" | "Machines" | "Agents";

export const [useSettings, provideSettings] =
  createContext<(page?: SettingsPage, focus?: Machine, trigger?: HTMLElement) => void>();
