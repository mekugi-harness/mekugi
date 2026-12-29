import { mergeConfig } from "vite";
import config from "./vite.config.ts";

// Keep profiling available for interactive builds, not embedded releases.
export default mergeConfig(config, {
  logLevel: "warn",
  build: { rolldownOptions: { checks: { bundlerTimings: false } } },
});
