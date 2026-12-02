import { afterAll } from "bun:test";
import { createServer } from "vite";

// Render with the same Svelte runtime instance that compiled components import.
export async function renderModules() {
  const server = await createServer({ server: { middlewareMode: true, hmr: false, watch: null } });
  afterAll(() => server.close());
  const load = (id) => server.ssrLoadModule(id);
  const { render } = await load("svelte/server");
  return { load, render };
}
