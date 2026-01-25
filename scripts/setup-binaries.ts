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

// === PHP Setup (all platforms) ===

/**
 * Downloads and extracts PHP binaries for all platforms.
 * - macOS/Linux: tar.gz archive, flat structure (php-fpm, php-cli)
 * - Windows: zip archive, isolated structure (php84/php-cgi.exe, php84/php-cli.exe)
 */
async function setupPhp(binariesDir: string): Promise<void> {
  const isWindows = process.platform === "win32";
  const archiveExt = isWindows ? "zip" : "tar.gz";
  const archiveName = `php-${PHP_VERSION}.${archiveExt}`;
  const archivePath = path.join(binariesDir, archiveName);
  const resourcePath = path.join(RESOURCES_DIR, archiveName);

  // Check binary path based on platform (must match Rust paths.rs conventions)
  // All platforms now use subdirectory structure: php84/php-fpm or php84/php-cgi.exe
  const checkBinaryPath = isWindows
    ? path.join(binariesDir, `php${PHP_SHORT}`, "php-cgi.exe")
    : path.join(binariesDir, `php${PHP_SHORT}`, "php-fpm");

  const { action } = determineSetupAction(checkBinaryPath, resourcePath, `PHP ${PHP_VERSION}`);
  if (action === "skip") return;

  // Fetch metadata (same format for all platforms now)
  const platform = process.platform === "darwin" ? "darwin" :
                   process.platform === "win32" ? "windows" : "linux";
  const arch = process.arch === "arm64" ? "arm64" : "x86_64";
  const metadata = await fetchJson<PhpMetadata>(
    `${BINARIES_URL}/metadata-php-${platform}-${arch}.json`
  );

  const versionMeta = metadata[PHP_VERSION];
  assertDefined(versionMeta, `PHP ${PHP_VERSION} not found in metadata`);
  assertDefined(versionMeta.filename, `PHP ${PHP_VERSION} missing 'filename' in metadata`);

  // Archive-only: copy local archive if exists, otherwise download
  if (action === "archive-only") {
    if (fs.existsSync(archivePath)) {
      await Bun.write(resourcePath, Bun.file(archivePath));
    } else {
      console.log(`  ↓ PHP ${PHP_VERSION} archive...`);
      await downloadFile(`${BINARIES_URL}/${versionMeta.filename}`, resourcePath);
    }
    console.log(`  ✓ PHP ${PHP_VERSION}`);
    return;
  }

  // Full: download, extract, keep archive for future use
  console.log(`  ↓ PHP ${PHP_VERSION}...`);
  await downloadFile(`${BINARIES_URL}/${versionMeta.filename}`, archivePath);

  console.log(`  → Extracting PHP binaries...`);

  if (isWindows) {
    // Windows: extract zip to version-specific directory
    const tempExtractDir = path.join(binariesDir, "php-extract-temp");
    if (fs.existsSync(tempExtractDir)) {
      fs.rmSync(tempExtractDir, { recursive: true });
    }
    fs.mkdirSync(tempExtractDir, { recursive: true });

    new AdmZip(archivePath).extractAllTo(tempExtractDir, true);

    // Find subfolder (e.g., php-8.4.16/)
    const tempContents = fs.readdirSync(tempExtractDir);
    const subDir = tempContents.find(
      (name) =>
        name.startsWith("php-") &&
        fs.statSync(path.join(tempExtractDir, name)).isDirectory()
    );

    const sourceDir = subDir ? path.join(tempExtractDir, subDir) : tempExtractDir;
    const versionDir = path.join(binariesDir, `php${PHP_SHORT}`);

    if (fs.existsSync(versionDir)) {
      fs.rmSync(versionDir, { recursive: true });
    }

    if (subDir) {
      fs.renameSync(sourceDir, versionDir);
      fs.rmSync(tempExtractDir, { recursive: true });
    } else {
      fs.renameSync(tempExtractDir, versionDir);
    }
  } else {
    // macOS/Linux: extract tar.gz to version subdirectory
    const versionDir = path.join(binariesDir, `php${PHP_SHORT}`);

    if (fs.existsSync(versionDir)) {
      fs.rmSync(versionDir, { recursive: true });
    }
    fs.mkdirSync(versionDir, { recursive: true });

    const tarball = await Bun.file(archivePath).bytes();
    await new Bun.Archive(tarball).extract(versionDir);

    // Make binaries executable
    for (const binary of ["php-fpm", "php-cli"]) {
      const binaryPath = path.join(versionDir, binary);
      if (fs.existsSync(binaryPath)) {
        makeExecutable(binaryPath);
      }
    }
  }

  await Bun.write(resourcePath, Bun.file(archivePath));
  console.log(`  ✓ PHP ${PHP_VERSION}`);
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

  // Setup PHP (all platforms use binaries.fadogen.app)
  await setupPhp(binariesDir);

  // Setup Composer (cross-platform, same .phar file)
  await setupComposer(binariesDir);

  console.log("\n[Fadogen] Ready!\n");
}

main().catch((err: Error) => {
  console.error(`[!] ${err.message}`);
  process.exit(1);
});
