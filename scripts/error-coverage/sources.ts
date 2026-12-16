import { existsSync, readFileSync } from "node:fs";
import { readErrorModule } from "./rust-source";
import { withoutComments } from "./scan";

export const RUST_FILE = "src-tauri/src/error.rs";
export const TS_FILE = "src/lib/utils.ts";
export const GUARD_FILE = "src/types/index.ts";

const errorModule = readErrorModule(RUST_FILE, (path) =>
  existsSync(path) ? readFileSync(path, "utf8") : undefined,
);
export const rustFiles = errorModule.files;
export const rustSource = withoutComments(errorModule.source, false, true);
/** Same file with the string literals blanked too, offsets preserved. EVERY
 *  declaration is looked up here rather than in `rustSource`: a message or a
 *  doc literal quoting `impl ErrorInfo for Example {` or `fn serialize` would
 *  otherwise be taken for the real thing. Bodies are then read from
 *  `rustSource` at the same offsets, literals intact, since they are the data
 *  this file compares. */
export const rustWithoutStrings = withoutComments(errorModule.source, true, true);
export const tsSource = withoutComments(readFileSync(TS_FILE, "utf8"));

export const LOCALES_DIR = "src/i18n/locales";
