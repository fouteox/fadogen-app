/**
 * License texts bundled into the installers. They live under
 * src-tauri/resources/licenses/, which tauri.conf.json maps to licenses/ in
 * every bundle: one <component>/LICENSE per third-party binary, rust.md from
 * cargo-about and the frontend notice from Vite.
 */

import fs from "fs";
import path from "path";

/**
 * The notice of the npm packages bundled into the interface, relative to both
 * the frontend build output and the resources directory. vite.config.ts has
 * Vite write it into dist/, and stage-frontend-license.ts copies it from there
 * into resources/ for the bundle.
 */
export const FRONTEND_NOTICE = "licenses/frontend.md";

/** Where the license text of a bundled component is written. */
export function bundledLicensePath(resourcesDir: string, component: string): string {
  return path.join(resourcesDir, "licenses", component, "LICENSE");
}

/**
 * Copies the LICENSE an upstream archive ships next to its binary. A missing
 * file throws, the way a missing binary does, so a release can never bundle
 * a program without the license text it is redistributed under.
 */
export function copyArchiveLicense(extractDir: string, destination: string, label: string): void {
  const source = path.join(extractDir, "LICENSE");
  if (!fs.existsSync(source)) {
    throw new Error(`${label}: the archive ships no LICENSE file`);
  }
  fs.mkdirSync(path.dirname(destination), { recursive: true });
  fs.copyFileSync(source, destination);
}

/**
 * Writes a license text fetched on its own, for a program released as a bare
 * binary. An empty body throws, as a missing file does.
 */
export function writeLicenseText(text: string, destination: string, label: string): void {
  if (text.trim().length === 0) {
    throw new Error(`${label}: the license text is empty`);
  }
  fs.mkdirSync(path.dirname(destination), { recursive: true });
  fs.writeFileSync(destination, text);
}

/**
 * Copies the frontend notice from the build output into the resources
 * directory. A missing notice throws: the interface would otherwise ship
 * without the license texts of the packages it bundles.
 */
export function stageFrontendNotice(distDir: string, resourcesDir: string): void {
  const source = path.join(distDir, FRONTEND_NOTICE);
  if (!fs.existsSync(source)) {
    throw new Error(`Frontend: ${source} is missing, check build.license in vite.config.ts`);
  }
  const destination = path.join(resourcesDir, FRONTEND_NOTICE);
  fs.mkdirSync(path.dirname(destination), { recursive: true });
  fs.copyFileSync(source, destination);
}
