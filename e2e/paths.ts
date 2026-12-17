import path from "node:path";

/** The repository root, whatever directory the suite is started from. */
export const ROOT = path.resolve(import.meta.dirname, "..");

/**
 * Where a run leaves its screenshots and logs: FADOGEN_E2E_OUTPUT, which the
 * workflow points at the directory it uploads, or e2e/output.
 */
export const OUTPUT = path.resolve(
  process.env.FADOGEN_E2E_OUTPUT ?? path.join(ROOT, "e2e", "output"),
);

export const SCREENSHOTS = path.join(OUTPUT, "screenshots");
export const LOGS = path.join(OUTPUT, "logs");

/**
 * The debug build that `tauri build --debug --no-bundle --features webdriver`
 * leaves in the target directory. Debug, because only a debug build may
 * carry the WebDriver server, and the frontend is embedded, so no dev server
 * runs beside it.
 */
export const APP_BINARY = path.join(
  ROOT,
  "src-tauri",
  "target",
  "debug",
  process.platform === "win32" ? "fadogen.exe" : "fadogen",
);

// This step must never attach a screenshot of the generated recovery words.
export const IDENTITY_TEST = "creates the user's identity and first team";
