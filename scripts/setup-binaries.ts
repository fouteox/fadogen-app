#!/usr/bin/env tsx
/**
 * Downloads and sets up Caddy and PHP binaries.
 *
 * Architecture:
 *   - Runtime (dev + prod): All binaries in app_data_dir/binaries/
 *   - Bundling: resources/ contains binaries/archives for Tauri build
 *   - Prod Linux: postinst moves to /usr/lib/fadogen/bin/ with setcap
 *
 * Both directories are always populated:
 *   - app_data_dir/binaries/ is used at runtime
 *   - resources/ is required by Tauri for build validation and bundling
 */

import fs, { createWriteStream } from "fs";
import path from "path";
import os from "os";
import { execSync } from "child_process";
import { Readable } from "stream";
import { pipeline } from "stream/promises";
import { x as extractTar } from "tar";
import AdmZip from "adm-zip";
import type { PlatformConfig, PhpMetadata } from "./types/index.js";
import { assertDefined } from "./types/index.js";

// === Constants ===

const RESOURCES_DIR = "src-tauri/resources";
const APP_IDENTIFIER = "app.fadogen.app";
const CADDY_VERSION = "2.10.2";
const BUNDLED_PHP_VERSION = "8.4";

// === Platform Paths ===

/**
 * Returns the app data directory path based on platform.
 * Mirrors Tauri's app_data_dir() behavior.
 */
function getAppDataDir(): string {
  const home = os.homedir();

  switch (process.platform) {
    case "darwin":
      return path.join(home, "Library", "Application Support", APP_IDENTIFIER);
    case "win32":
      return path.join(
        process.env.APPDATA || path.join(home, "AppData", "Roaming"),
        APP_IDENTIFIER
      );
    default: // linux
      return path.join(
        process.env.XDG_DATA_HOME || path.join(home, ".local", "share"),
        APP_IDENTIFIER
      );
  }
}

/**
 * Returns the binaries directory within app data.
 */
function getBinariesDir(): string {
  return path.join(getAppDataDir(), "binaries");
}

function getPhpMetadataUrl(): string {
  const platform = process.platform === "darwin" ? "darwin" : "linux";
  const arch = process.arch === "arm64" ? "arm64" : "x86_64";
  return `https://binaries.fadogen.app/metadata-php-${platform}-${arch}.json`;
}

// === Platform Config ===

const PLATFORM_CONFIGS: Record<string, PlatformConfig> = {
  "darwin-arm64": {
    targetTriple: "aarch64-apple-darwin",
    phpSapi: "fpm",
    caddyAsset: "mac_arm64.tar.gz",
  },
  "darwin-x64": {
    targetTriple: "x86_64-apple-darwin",
    phpSapi: "fpm",
    caddyAsset: "mac_amd64.tar.gz",
  },
  "win32-x64": {
    targetTriple: "x86_64-pc-windows-msvc",
    phpSapi: "cgi",
    caddyAsset: "windows_amd64.zip",
  },
  "linux-x64": {
    targetTriple: "x86_64-unknown-linux-gnu",
    phpSapi: "fpm",
    caddyAsset: "linux_amd64.tar.gz",
  },
  "linux-arm64": {
    targetTriple: "aarch64-unknown-linux-gnu",
    phpSapi: "fpm",
    caddyAsset: "linux_arm64.tar.gz",
  },
};

function getPlatformConfig(): PlatformConfig | null {
  const key = `${process.platform}-${process.arch}`;
  return PLATFORM_CONFIGS[key] ?? null;
}

// === Helpers ===

async function fetchJson<T>(url: string): Promise<T> {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
  return res.json() as Promise<T>;
}

async function downloadFile(url: string, dest: string): Promise<void> {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
  if (!res.body) throw new Error(`No response body for ${url}`);
  const nodeStream = Readable.fromWeb(
    res.body as import("stream/web").ReadableStream
  );
  await pipeline(nodeStream, createWriteStream(dest));
}

function versionShort(v: string): string {
  return v.replace(".", "");
}

// === Linux Capabilities ===

/**
 * Sets CAP_NET_BIND_SERVICE capability on Caddy binary (Linux only).
 * This allows Caddy to bind to privileged ports (80, 443) without root.
 * Uses pkexec for graphical polkit authentication dialog.
 */
function setCaddyCapabilities(caddyPath: string): void {
  // Check if capabilities are already set
  try {
    const output = execSync(`getcap "${caddyPath}"`, { encoding: "utf8" });
    if (output.includes("cap_net_bind_service")) {
      console.log("  ✓ Caddy capabilities already set");
      return;
    }
  } catch (e) {
    // getcap not installed or failed - proceed to set capabilities
    console.log(`  → getcap check skipped: ${e instanceof Error ? e.message : "command not available"}`);
  }

  console.log("  → Setting Caddy capabilities (requires admin password)...");
  try {
    // Use pkexec for graphical polkit authentication dialog
    execSync(`pkexec setcap 'cap_net_bind_service=+ep' "${caddyPath}"`, {
      stdio: "inherit",
    });
    console.log("  ✓ Caddy capabilities set");
  } catch {
    console.warn("  ⚠ Could not set capabilities automatically.");
    console.warn(
      `    Run manually: sudo setcap 'cap_net_bind_service=+ep' "${caddyPath}"`
    );
  }
}

// === Caddy Setup ===

/**
 * Downloads and extracts Caddy binary.
 * - Extracts to app_data_dir/binaries/ (for runtime)
 * - Copies to resources/ (for Tauri bundling)
 * - On Linux, applies setcap for privileged port binding
 */
async function setupCaddy(config: PlatformConfig): Promise<void> {
  const binariesDir = getBinariesDir();
  const isWindows = config.caddyAsset.endsWith(".zip");
  const ext = config.caddyAsset.endsWith(".tar.gz") ? "tar.gz" : "zip";
  const binaryName = isWindows ? "caddy.exe" : "caddy";
  const binaryPath = path.join(binariesDir, binaryName);
  const resourcePath = path.join(RESOURCES_DIR, binaryName);

  // Check if binary already exists in both locations
  const binaryExists = fs.existsSync(binaryPath);
  const resourceExists = fs.existsSync(resourcePath);

  if (binaryExists && resourceExists) {
    console.log(`  ✓ Caddy ${CADDY_VERSION}`);
    // On Linux, ensure capabilities are set
    if (process.platform === "linux") {
      setCaddyCapabilities(binaryPath);
    }
    return;
  }

  // If binary exists but not in resources, just copy it
  if (binaryExists && !resourceExists) {
    fs.copyFileSync(binaryPath, resourcePath);
    console.log(`  ✓ Caddy ${CADDY_VERSION}`);
    if (process.platform === "linux") {
      setCaddyCapabilities(binaryPath);
    }
    return;
  }

  const url = `https://github.com/caddyserver/caddy/releases/download/v${CADDY_VERSION}/caddy_${CADDY_VERSION}_${config.caddyAsset}`;

  // Download to temp file
  const tempArchive = path.join(binariesDir, `caddy-temp.${ext}`);

  console.log(`  ↓ Caddy ${CADDY_VERSION}...`);
  await downloadFile(url, tempArchive);

  try {
    console.log(`  → Extracting Caddy binary...`);

    if (ext === "tar.gz") {
      await extractTar({ file: tempArchive, cwd: binariesDir });
      fs.renameSync(path.join(binariesDir, "caddy"), binaryPath);
      fs.chmodSync(binaryPath, 0o755);
    } else {
      new AdmZip(tempArchive).extractAllTo(binariesDir, true);
      fs.renameSync(path.join(binariesDir, "caddy.exe"), binaryPath);
    }

    // Cleanup archive extras
    for (const f of ["LICENSE", "README.md"]) {
      const p = path.join(binariesDir, f);
      if (fs.existsSync(p)) fs.unlinkSync(p);
    }

    // Copy to resources/ for Tauri bundling
    fs.copyFileSync(binaryPath, resourcePath);

    console.log(`  ✓ Caddy ${CADDY_VERSION}`);

    // On Linux, set capabilities for privileged port binding
    if (process.platform === "linux") {
      setCaddyCapabilities(binaryPath);
    }
  } finally {
    // Cleanup temp archive
    if (fs.existsSync(tempArchive)) fs.unlinkSync(tempArchive);
  }
}

// === PHP Setup (macOS/Linux) ===

/**
 * Downloads and extracts PHP binaries for macOS/Linux.
 * - Extracts to app_data_dir/binaries/ (for runtime)
 * - Copies archive to resources/ (for Tauri bundling)
 */
async function setupPhpUnix(metadata: PhpMetadata): Promise<void> {
  const binariesDir = getBinariesDir();
  const version = BUNDLED_PHP_VERSION;
  const short = versionShort(version);
  const fpmBinaryName = `php${short}-fpm`;
  const fpmBinaryPath = path.join(binariesDir, fpmBinaryName);
  const archiveName = `php-${version}.tar.gz`;
  const resourcePath = path.join(RESOURCES_DIR, archiveName);

  // Check if PHP is already extracted and archive exists in resources
  const binaryExists = fs.existsSync(fpmBinaryPath);
  const resourceExists = fs.existsSync(resourcePath);

  if (binaryExists && resourceExists) {
    console.log(`  ✓ PHP ${version}`);
    return;
  }

  const versionMeta = metadata[version];
  assertDefined(versionMeta, `PHP ${version} not found in metadata`);
  assertDefined(
    versionMeta.filename,
    `PHP ${version} missing 'filename' in metadata`
  );

  const url = `https://binaries.fadogen.app/${versionMeta.filename}`;

  // If binary exists but archive doesn't, just download archive for resources
  if (binaryExists && !resourceExists) {
    console.log(`  ↓ PHP ${version} archive...`);
    await downloadFile(url, resourcePath);
    console.log(`  ✓ PHP ${version}`);
    return;
  }

  // Download archive
  const tempArchive = path.join(binariesDir, archiveName);
  console.log(`  ↓ PHP ${version}...`);
  await downloadFile(url, tempArchive);

  try {
    console.log(`  → Extracting PHP binaries...`);

    // Extract archive
    await extractTar({ file: tempArchive, cwd: binariesDir });

    // The archive extracts to php-8.4/ subdirectory, move binaries up
    const extractedDir = path.join(binariesDir, `php-${version}`);
    if (fs.existsSync(extractedDir)) {
      // Move main binaries
      for (const binary of ["fpm", "cli"]) {
        const src = path.join(extractedDir, `php${short}-${binary}`);
        const dest = path.join(binariesDir, `php${short}-${binary}`);
        if (fs.existsSync(src)) {
          fs.renameSync(src, dest);
          fs.chmodSync(dest, 0o755);
        }
      }

      // Move extensions directory
      const extSrc = path.join(extractedDir, "extensions");
      const extDest = path.join(binariesDir, `extensions-${short}`);
      if (fs.existsSync(extSrc) && !fs.existsSync(extDest)) {
        fs.renameSync(extSrc, extDest);
      }

      // Cleanup extracted directory
      fs.rmSync(extractedDir, { recursive: true });
    }

    // Copy archive to resources/ for Tauri bundling
    fs.copyFileSync(tempArchive, resourcePath);

    console.log(`  ✓ PHP ${version}`);
  } finally {
    // Cleanup temp archive
    if (fs.existsSync(tempArchive)) fs.unlinkSync(tempArchive);
  }
}

// === PHP Setup (Windows) ===

/**
 * Downloads and extracts PHP binaries for Windows.
 * - Extracts to app_data_dir/binaries/ (for runtime)
 * - Creates archive in resources/ (for Tauri bundling)
 */
async function setupPhpWindows(metadata: PhpMetadata): Promise<void> {
  const binariesDir = getBinariesDir();
  const version = BUNDLED_PHP_VERSION;
  const short = versionShort(version);
  const cgiBinaryName = `php${short}-cgi.exe`;
  const cgiBinaryPath = path.join(binariesDir, cgiBinaryName);
  const archiveName = `php-${version}.zip`;
  const resourcePath = path.join(RESOURCES_DIR, archiveName);

  // Check if PHP is already extracted and archive exists in resources
  const binaryExists = fs.existsSync(cgiBinaryPath);
  const resourceExists = fs.existsSync(resourcePath);

  if (binaryExists && resourceExists) {
    console.log(`  ✓ PHP ${version}`);
    return;
  }

  // If binary exists but archive doesn't, create archive for resources
  if (binaryExists && !resourceExists) {
    console.log(`  → Creating PHP archive...`);
    await createWindowsPhpArchive(binariesDir, resourcePath);
    console.log(`  ✓ PHP ${version}`);
    return;
  }

  const versionMeta = metadata[version];
  assertDefined(versionMeta, `PHP ${version} not found in metadata`);
  assertDefined(
    versionMeta.latest,
    `PHP ${version} missing 'latest' in metadata`
  );

  const fullVersion = versionMeta.latest;
  const vsVersion = parseFloat(version) >= 8.4 ? "vs17" : "vs16";
  const url = `https://windows.php.net/downloads/releases/php-${fullVersion}-nts-Win32-${vsVersion}-x64.zip`;
  const downloadedZip = path.join(binariesDir, `php-${version}-download.zip`);

  console.log(`  ↓ PHP ${version} (${fullVersion})...`);
  await downloadFile(url, downloadedZip);

  try {
    console.log(`  → Extracting PHP binaries...`);

    // Extract directly to binaries dir
    new AdmZip(downloadedZip).extractAllTo(binariesDir, true);

    // Rename binaries to match our naming convention
    const phpCgi = path.join(binariesDir, "php-cgi.exe");
    const phpCli = path.join(binariesDir, "php.exe");
    if (fs.existsSync(phpCgi)) {
      fs.renameSync(phpCgi, path.join(binariesDir, `php${short}-cgi.exe`));
    }
    if (fs.existsSync(phpCli)) {
      fs.renameSync(phpCli, path.join(binariesDir, `php${short}-cli.exe`));
    }

    // Configure php.ini
    configurePhpIni(binariesDir);

    // Cleanup unnecessary files
    for (const f of [
      "news.txt",
      "README.md",
      "snapshot.txt",
      "license.txt",
      "php.ini-production",
    ]) {
      const p = path.join(binariesDir, f);
      if (fs.existsSync(p)) fs.unlinkSync(p);
    }

    // Create archive for resources/
    await createWindowsPhpArchive(binariesDir, resourcePath);

    console.log(`  ✓ PHP ${version}`);
  } finally {
    if (fs.existsSync(downloadedZip)) fs.unlinkSync(downloadedZip);
  }
}

/**
 * Creates a PHP archive for Windows bundling.
 */
async function createWindowsPhpArchive(
  binariesDir: string,
  destPath: string
): Promise<void> {
  const version = BUNDLED_PHP_VERSION;
  const short = versionShort(version);

  const zip = new AdmZip();

  // Add PHP binaries
  const filesToAdd = [`php${short}-cgi.exe`, `php${short}-cli.exe`, "php.ini"];

  for (const file of filesToAdd) {
    const filePath = path.join(binariesDir, file);
    if (fs.existsSync(filePath)) {
      zip.addLocalFile(filePath, `php-${version}`);
    }
  }

  // Add ext directory
  const extDir = path.join(binariesDir, "ext");
  if (fs.existsSync(extDir)) {
    zip.addLocalFolder(extDir, `php-${version}/ext`);
  }

  zip.writeZip(destPath);
}

function configurePhpIni(phpDir: string): void {
  const src = path.join(phpDir, "php.ini-development");
  const dest = path.join(phpDir, "php.ini");

  if (!fs.existsSync(src)) return;

  let content = fs.readFileSync(src, "utf8");

  // Enable extension_dir (relative path)
  content = content.replace(
    /;extension_dir = "ext"/,
    'extension_dir = "ext"'
  );

  // Enable required extensions for Laravel/Fadogen
  const exts = [
    "bz2",
    "curl",
    "fileinfo",
    "gd",
    "intl",
    "mbstring",
    "exif",
    "openssl",
    "pdo_sqlite",
    "sockets",
    "sodium",
    "sqlite3",
    "zip",
  ];
  for (const ext of exts) {
    content = content.replace(
      new RegExp(`;extension=${ext}\\b`),
      `extension=${ext}`
    );
  }

  fs.writeFileSync(dest, content);
  fs.unlinkSync(src);
}

// === Main ===

async function main(): Promise<void> {
  const config = getPlatformConfig();
  if (!config) {
    console.warn(
      `[!] Unsupported platform: ${process.platform}/${process.arch}`
    );
    console.warn("[!] Binary setup skipped - manual setup required\n");
    return;
  }

  const binariesDir = getBinariesDir();
  fs.mkdirSync(binariesDir, { recursive: true });
  fs.mkdirSync(RESOURCES_DIR, { recursive: true });

  console.log(
    `\n[Fadogen] Setting up binaries (${config.targetTriple})...\n`
  );
  console.log(`  Runtime:  ${binariesDir}`);
  console.log(`  Bundling: ${path.resolve(RESOURCES_DIR)}\n`);

  // Fetch PHP metadata
  const metadata = await fetchJson<PhpMetadata>(getPhpMetadataUrl());

  // Setup Caddy (all platforms)
  await setupCaddy(config);

  // Setup PHP based on platform
  if (config.phpSapi === "fpm") {
    await setupPhpUnix(metadata);
  } else {
    await setupPhpWindows(metadata);
  }

  console.log("\n[Fadogen] Ready!\n");
}

main().catch((err: Error) => {
  console.error(`[!] ${err.message}`);
  process.exit(1);
});
