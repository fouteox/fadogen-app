/**
 * Opens the catalogues of binaries.fadogen.app, as src-tauri/src/infra/catalogue.rs
 * does: what the installer bundles comes from the archives they name.
 */

import fs from "fs";
import os from "os";
import path from "path";

/** The keys whose signature is accepted, shared with the app. */
export const CATALOGUE_SIGNERS = "src-tauri/catalogue-signers";

/** Both the identity of the signer and the only use its signatures are good for. */
const SCOPE = "catalogue@fadogen.app";

function record(value: unknown, file: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null) {
    throw new Error(`${file}: not a sealed catalogue`);
  }
  return value as Record<string, unknown>;
}

/**
 * The catalogue the document `sealed` holds, once proven to be `file` as it
 * was published. `ssh-keygen` verifies the signature: macOS, Windows and Git
 * all bring it.
 */
export function openCatalogue(file: string, sealed: unknown, signers = CATALOGUE_SIGNERS): unknown {
  const { signed, signature } = record(sealed, file);
  if (typeof signed !== "string" || typeof signature !== "string") {
    throw new Error(`${file}: not a sealed catalogue`);
  }
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "catalogue-"));
  try {
    const signatureFile = path.join(directory, "signature");
    fs.writeFileSync(signatureFile, signature);
    const verified = Bun.spawnSync(
      ["ssh-keygen", "-Y", "verify", "-f", signers, "-I", SCOPE, "-n", SCOPE, "-s", signatureFile],
      { stdin: Buffer.from(signed) },
    );
    if (!verified.success) {
      throw new Error(`${file}: signature refused, ${verified.stderr.toString().trim()}`);
    }
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
  const { name, catalogue } = record(JSON.parse(signed), file);
  if (name !== file) {
    throw new Error(`${file}: it holds ${String(name)}`);
  }
  return catalogue;
}
