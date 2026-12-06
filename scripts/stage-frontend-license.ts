#!/usr/bin/env bun
/**
 * Runs after `vp build` and copies the notice Vite wrote for the bundled npm
 * packages into src-tauri/resources/licenses/, for the bundle.
 */

import { stageFrontendNotice } from "./bundled-licenses.js";

try {
  stageFrontendNotice("dist", "src-tauri/resources");
} catch (err) {
  console.error(`[!] ${err instanceof Error ? err.message : String(err)}`);
  process.exit(1);
}
