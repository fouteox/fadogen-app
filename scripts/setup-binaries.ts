#!/usr/bin/env bun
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

import fs from "fs";
import path from "path";
import AdmZip from "adm-zip";
import type { PlatformConfig, PhpMetadata, ComposerMetadata } from "./types/index.js";
import { assertDefined } from "./types/index.js";

// === Constants ===

const RESOURCES_DIR = "src-tauri/resources";
const APP_IDENTIFIER = "app.fadogen.app";

const CADDY_VERSION = "2.10.2";
const PHP_VERSION = "8.4";
const PHP_SHORT = PHP_VERSION.replace(".", "");

const BINARIES_URL = "https://binaries.fadogen.app";
const CADDY_URL = "https://github.com/caddyserver/caddy/releases/download";
const PHP_WINDOWS_URL = "https://windows.php.net/downloads/releases";
const PHP_VS_VERSION = "vs17"; // VS2022 pour PHP 8.4+

// Xdebug constants (Windows only)
const XDEBUG_VERSION = "3.5.0";
const XDEBUG_BASE_URL = "https://xdebug.org/files";

// === Platform Paths ===

/**
 * Returns the app data directory path based on platform.
 * Mirrors Tauri's app_data_dir() behavior.
 */
function getAppDataDir(): string {
  const home = Bun.env.HOME ?? Bun.env.USERPROFILE ?? "";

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

type SetupAction = "skip" | "archive-only" | "full";

function determineSetupAction(
  binaryPath: string,
  resourcePath: string,
  label: string
): { action: SetupAction; binaryPath: string; resourcePath: string } {
  const needsDownload = !fs.existsSync(binaryPath);
  const needsResourceCopy = !fs.existsSync(resourcePath);

  if (!needsDownload && !needsResourceCopy) {
    console.log(`  ✓ ${label}`);
    return { action: "skip", binaryPath, resourcePath };
  }

  if (!needsDownload && needsResourceCopy) {
    return { action: "archive-only", binaryPath, resourcePath };
  }

  return { action: "full", binaryPath, resourcePath };
}

function makeExecutable(filePath: string): void {
  if (process.platform !== "win32") {
    fs.chmodSync(filePath, 0o755);
  }
}

async function fetchJson<T>(url: string): Promise<T> {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
  return res.json() as Promise<T>;
}

async function downloadFile(url: string, dest: string): Promise<void> {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
  await Bun.write(dest, await res.arrayBuffer());
}

function cleanupFiles(dir: string, files: string[]): void {
  for (const f of files) {
    const p = path.join(dir, f);
    if (fs.existsSync(p)) fs.unlinkSync(p);
  }
}

// === Linux Capabilities ===

/**
 * Sets CAP_NET_BIND_SERVICE capability on Caddy binary (Linux only).
 * This allows Caddy to bind to privileged ports (80, 443) without root.
 * Uses pkexec for graphical polkit authentication dialog.
 */
function setCaddyCapabilities(caddyPath: string): void {
  // Check if capabilities are already set
  const result = Bun.spawnSync(["getcap", caddyPath]);
  if (result.success) {
    const output = result.stdout.toString();
    if (output.includes("cap_net_bind_service")) {
      console.log("  ✓ Caddy capabilities already set");
      return;
    }
  } else {
    // getcap not installed or failed - proceed to set capabilities
    console.log("  → getcap check skipped: command not available");
  }

  console.log("  → Setting Caddy capabilities (requires admin password)...");
  const setcapResult = Bun.spawnSync(
    ["pkexec", "setcap", "cap_net_bind_service=+ep", caddyPath],
    { stdio: ["inherit", "inherit", "inherit"] }
  );

  if (setcapResult.success) {
    console.log("  ✓ Caddy capabilities set");
  } else {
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
async function setupCaddy(
  config: PlatformConfig,
  binariesDir: string
): Promise<void> {
  const isZip = config.caddyAsset.endsWith(".zip");
  const binaryName = isZip ? "caddy.exe" : "caddy";
  const binaryPath = path.join(binariesDir, binaryName);
  const resourcePath = path.join(RESOURCES_DIR, binaryName);

  const { action } = determineSetupAction(binaryPath, resourcePath, `Caddy ${CADDY_VERSION}`);
  if (action === "skip") {
    if (process.platform === "linux") setCaddyCapabilities(binaryPath);
    return;
  }

  if (action === "archive-only") {
    await Bun.write(resourcePath, Bun.file(binaryPath));
    console.log(`  ✓ Caddy ${CADDY_VERSION}`);
    if (process.platform === "linux") setCaddyCapabilities(binaryPath);
    return;
  }

  const url = `${CADDY_URL}/v${CADDY_VERSION}/caddy_${CADDY_VERSION}_${config.caddyAsset}`;
  const tempArchive = path.join(binariesDir, isZip ? "caddy-temp.zip" : "caddy-temp.tar.gz");

  console.log(`  ↓ Caddy ${CADDY_VERSION}...`);
  await downloadFile(url, tempArchive);

  try {
    console.log(`  → Extracting Caddy binary...`);

    if (!isZip) {
      const tarball = await Bun.file(tempArchive).bytes();
      await new Bun.Archive(tarball).extract(binariesDir);
      fs.renameSync(path.join(binariesDir, "caddy"), binaryPath);
      makeExecutable(binaryPath);
    } else {
      new AdmZip(tempArchive).extractAllTo(binariesDir, true);
      fs.renameSync(path.join(binariesDir, "caddy.exe"), binaryPath);
    }

    cleanupFiles(binariesDir, ["LICENSE", "README.md"]);
  } finally {
    if (fs.existsSync(tempArchive)) fs.unlinkSync(tempArchive);
  }

  await Bun.write(resourcePath, Bun.file(binaryPath));
  console.log(`  ✓ Caddy ${CADDY_VERSION}`);

  if (process.platform === "linux") {
    setCaddyCapabilities(binaryPath);
  }
}

// === PHP Setup (macOS/Linux) ===

/**
 * Downloads and extracts PHP binaries for macOS/Linux.
 * - Extracts to app_data_dir/binaries/ (for runtime)
 * - Copies archive to resources/ (for Tauri bundling)
 */
async function setupPhpUnix(
  metadata: PhpMetadata,
  binariesDir: string
): Promise<void> {
  const fpmBinaryPath = path.join(binariesDir, "php-fpm");
  const archiveName = `php-${PHP_VERSION}.tar.gz`;
  const archivePath = path.join(binariesDir, archiveName);
  const resourcePath = path.join(RESOURCES_DIR, archiveName);

  const { action } = determineSetupAction(fpmBinaryPath, resourcePath, `PHP ${PHP_VERSION}`);
  if (action === "skip") return;

  // Archive-only: copy local archive if exists, otherwise download
  if (action === "archive-only") {
    if (fs.existsSync(archivePath)) {
      await Bun.write(resourcePath, Bun.file(archivePath));
    } else {
      const versionMeta = metadata[PHP_VERSION];
      assertDefined(versionMeta, `PHP ${PHP_VERSION} not found in metadata`);
      assertDefined(versionMeta.filename, `PHP ${PHP_VERSION} missing 'filename' in metadata`);
      console.log(`  ↓ PHP ${PHP_VERSION} archive...`);
      await downloadFile(`${BINARIES_URL}/${versionMeta.filename}`, resourcePath);
    }
    console.log(`  ✓ PHP ${PHP_VERSION}`);
    return;
  }

  // Full: download, extract, keep archive for future use
  const versionMeta = metadata[PHP_VERSION];
  assertDefined(versionMeta, `PHP ${PHP_VERSION} not found in metadata`);
  assertDefined(versionMeta.filename, `PHP ${PHP_VERSION} missing 'filename' in metadata`);

  console.log(`  ↓ PHP ${PHP_VERSION}...`);
  await downloadFile(`${BINARIES_URL}/${versionMeta.filename}`, archivePath);

  console.log(`  → Extracting PHP binaries...`);
  const tarball = await Bun.file(archivePath).bytes();
  await new Bun.Archive(tarball).extract(binariesDir);

  // Make binaries executable
  for (const binary of ["php-fpm", "php-cli"]) {
    const binaryPath = path.join(binariesDir, binary);
    if (fs.existsSync(binaryPath)) {
      makeExecutable(binaryPath);
    }
  }

  await Bun.write(resourcePath, Bun.file(archivePath));
  console.log(`  ✓ PHP ${PHP_VERSION}`);
}

// === PHP Setup (Windows) ===

/**
 * Downloads and extracts PHP binaries for Windows.
 * Each PHP version is isolated in its own subdirectory to avoid DLL conflicts.
 * Structure: binaries/php84/php-cgi.exe, binaries/php84/ext/*, binaries/php84/*.dll
 */
async function setupPhpWindows(binariesDir: string): Promise<void> {
  // New isolated structure: binaries/php84/
  const versionDir = path.join(binariesDir, `php${PHP_SHORT}`);
  const cgiBinaryPath = path.join(versionDir, "php-cgi.exe");
  const archiveName = `php-${PHP_VERSION}.zip`;
  const archivePath = path.join(binariesDir, archiveName);
  const resourcePath = path.join(RESOURCES_DIR, archiveName);

  const { action } = determineSetupAction(cgiBinaryPath, resourcePath, `PHP ${PHP_VERSION}`);
  if (action === "skip") return;

  // Archive-only: ensure Xdebug is present, then copy/recreate archive
  if (action === "archive-only") {
    // Ensure Xdebug is downloaded before creating archive
    await downloadXdebugDll(versionDir);

    // Always recreate archive to ensure Xdebug is included
    console.log(`  → Creating PHP archive...`);
    await createWindowsPhpArchive(versionDir, archivePath);
    await Bun.write(resourcePath, Bun.file(archivePath));
    console.log(`  ✓ PHP ${PHP_VERSION}`);
    return;
  }

  // Full: download, extract to version-specific directory
  const metadataUrl = `${PHP_WINDOWS_URL}/releases.json`;
  const releases = await fetchJson<Record<string, { version: string }>>(metadataUrl);
  const versionKey = Object.keys(releases).find((k) => k.startsWith(PHP_VERSION));
  assertDefined(versionKey, `PHP ${PHP_VERSION} not found in Windows releases`);

  const fullVersion = releases[versionKey].version;
  const url = `${PHP_WINDOWS_URL}/php-${fullVersion}-nts-Win32-${PHP_VS_VERSION}-x64.zip`;
  const downloadedZip = path.join(binariesDir, `php-download.zip`);

  console.log(`  ↓ PHP ${PHP_VERSION} (${fullVersion})...`);
  await downloadFile(url, downloadedZip);

  try {
    console.log(`  → Extracting PHP binaries...`);

    // Create a temp directory for extraction
    const tempExtractDir = path.join(binariesDir, `php-extract-temp`);
    if (fs.existsSync(tempExtractDir)) {
      fs.rmSync(tempExtractDir, { recursive: true });
    }
    fs.mkdirSync(tempExtractDir, { recursive: true });

    // Extract to temp directory
    new AdmZip(downloadedZip).extractAllTo(tempExtractDir, true);

    // Find the actual content - either a subfolder or direct files
    const tempContents = fs.readdirSync(tempExtractDir);
    const subDir = tempContents.find(
      (name) =>
        name.startsWith("php-") &&
        fs.statSync(path.join(tempExtractDir, name)).isDirectory()
    );

    // Source is either the subfolder or the temp dir itself
    const sourceDir = subDir
      ? path.join(tempExtractDir, subDir)
      : tempExtractDir;

    // Move to version-specific directory
    if (fs.existsSync(versionDir)) {
      fs.rmSync(versionDir, { recursive: true });
    }

    if (subDir) {
      // Just rename the subfolder
      fs.renameSync(sourceDir, versionDir);
      fs.rmSync(tempExtractDir, { recursive: true });
    } else {
      // Rename temp dir itself
      fs.renameSync(tempExtractDir, versionDir);
    }

    // Rename php.exe -> php-cli.exe (php-cgi.exe keeps its name)
    const phpCli = path.join(versionDir, "php.exe");
    if (fs.existsSync(phpCli)) {
      fs.renameSync(phpCli, path.join(versionDir, "php-cli.exe"));
    }

    // php.ini is generated by config.rs, not here
    cleanupFiles(versionDir, [
      "news.txt",
      "README.md",
      "snapshot.txt",
      "license.txt",
      "php.ini-production",
      "php.ini-development",
      "php.ini",
    ]);

    // Download Xdebug before creating archive (so it's included)
    await downloadXdebugDll(versionDir);

    // Create and keep archive for future use (includes Xdebug)
    await createWindowsPhpArchive(versionDir, archivePath);
    await Bun.write(resourcePath, Bun.file(archivePath));
    console.log(`  ✓ PHP ${PHP_VERSION}`);
  } finally {
    if (fs.existsSync(downloadedZip)) fs.unlinkSync(downloadedZip);
  }
}

/**
 * Creates a PHP archive for Windows bundling.
 * Archives the version-specific directory structure (all files and subdirectories).
 */
async function createWindowsPhpArchive(
  versionDir: string,
  destPath: string
): Promise<void> {
  const zip = new AdmZip();

  // Files to exclude from archive (docs, ini templates)
  const excluded = [
    "news.txt",
    "README.md",
    "snapshot.txt",
    "license.txt",
    "php.ini-production",
    "php.ini-development",
    "php.ini", // php.ini is generated by config.rs, not bundled
  ];

  // Add all files from version directory
  const allFiles = fs.readdirSync(versionDir);
  for (const file of allFiles) {
    const filePath = path.join(versionDir, file);
    const stat = fs.statSync(filePath);

    if (stat.isFile() && !excluded.includes(file)) {
      zip.addLocalFile(filePath, `php-${PHP_VERSION}`);
    }
  }

  // Add all subdirectories (ext, dev, lib, extras)
  for (const dir of ["ext", "dev", "lib", "extras"]) {
    const dirPath = path.join(versionDir, dir);
    if (fs.existsSync(dirPath)) {
      zip.addLocalFolder(dirPath, `php-${PHP_VERSION}/${dir}`);
    }
  }

  zip.writeZip(destPath);
}

// === Xdebug Setup (Windows) ===

/**
 * Downloads Xdebug DLL for a PHP version on Windows.
 * Xdebug is placed in the ext/ directory of the PHP version.
 */
async function downloadXdebugDll(versionDir: string): Promise<void> {
  const extDir = path.join(versionDir, "ext");
  const xdebugPath = path.join(extDir, "php_xdebug.dll");

  // Skip if already installed
  if (fs.existsSync(xdebugPath)) {
    console.log(`  ✓ Xdebug ${XDEBUG_VERSION}`);
    return;
  }

  // Ensure ext directory exists
  fs.mkdirSync(extDir, { recursive: true });

  // Build URL: php_xdebug-{VERSION}-{PHP_VERSION}-nts-{VS}-x86_64.dll
  const url = `${XDEBUG_BASE_URL}/php_xdebug-${XDEBUG_VERSION}-${PHP_VERSION}-nts-${PHP_VS_VERSION}-x86_64.dll`;

  console.log(`  ↓ Xdebug ${XDEBUG_VERSION}...`);
  await downloadFile(url, xdebugPath);
  console.log(`  ✓ Xdebug ${XDEBUG_VERSION}`);
}

// === Composer Setup ===

/**
 * Downloads and extracts Composer.
 * - Extracts to app_data_dir/binaries/ (for runtime)
 * - Copies to resources/ (for Tauri bundling)
 */
async function setupComposer(binariesDir: string): Promise<void> {
  const pharPath = path.join(binariesDir, "composer.phar");
  const resourcePath = path.join(RESOURCES_DIR, "composer.phar");

  const { action } = determineSetupAction(pharPath, resourcePath, "Composer");
  if (action === "skip") return;

  if (action === "archive-only") {
    await Bun.write(resourcePath, Bun.file(pharPath));
    console.log("  ✓ Composer");
    return;
  }

  // Fetch metadata
  const metadata = await fetchJson<ComposerMetadata>(
    `${BINARIES_URL}/metadata-composer.json`
  );
  const url = `${BINARIES_URL}/${metadata.filename}`;
  const tempArchive = path.join(binariesDir, "composer-temp.tar.gz");

  console.log(`  ↓ Composer ${metadata.latest}...`);
  await downloadFile(url, tempArchive);

  try {
    console.log(`  → Extracting Composer...`);
    const tarball = await Bun.file(tempArchive).bytes();
    await new Bun.Archive(tarball).extract(binariesDir);

    // Rename extracted "composer" to "composer.phar"
    const extractedPath = path.join(binariesDir, "composer");
    if (fs.existsSync(extractedPath)) {
      fs.renameSync(extractedPath, pharPath);
    }
  } finally {
    if (fs.existsSync(tempArchive)) fs.unlinkSync(tempArchive);
  }

  await Bun.write(resourcePath, Bun.file(pharPath));
  console.log(`  ✓ Composer ${metadata.latest}`);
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

  // Setup Caddy (all platforms)
  await setupCaddy(config, binariesDir);

  // Setup PHP based on platform
  if (config.phpSapi === "fpm") {
    const platform = process.platform === "darwin" ? "darwin" : "linux";
    const arch = process.arch === "arm64" ? "arm64" : "x86_64";
    const metadata = await fetchJson<PhpMetadata>(
      `${BINARIES_URL}/metadata-php-${platform}-${arch}.json`
    );
    await setupPhpUnix(metadata, binariesDir);
  } else {
    await setupPhpWindows(binariesDir);
  }

  // Setup Composer (cross-platform, same .phar file)
  await setupComposer(binariesDir);

  console.log("\n[Fadogen] Ready!\n");
}

main().catch((err: Error) => {
  console.error(`[!] ${err.message}`);
  process.exit(1);
});
