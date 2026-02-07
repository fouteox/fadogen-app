#!/usr/bin/env bun
/**
 * Downloads and sets up Caddy and PHP binaries.
 *
 * Architecture:
 *   - Runtime (dev + prod): All binaries in app_data_dir/bin/
 *   - Bundling: resources/ contains binaries/archives for Tauri build
 *   - Prod Linux: postinst moves to /usr/lib/spin/bin/ with setcap
 *
 * Both directories are always populated:
 *   - app_data_dir/bin/ is used at runtime
 *   - resources/ is required by Tauri for build validation and bundling
 */

import fs from "fs";
import path from "path";
import AdmZip from "adm-zip";
import type { PlatformConfig, PhpMetadata, ComposerMetadata, EndOfLifeAPIResponse, GitHubRelease } from "./types/index.js";
import { assertDefined } from "./types/index.js";
import crypto from "crypto";

// === Constants ===

const RESOURCES_DIR = "src-tauri/resources";
const APP_IDENTIFIER = "app.spin.app";

const CADDY_VERSION = "2.10.2";

const BINARIES_URL = "https://binaries.fadogen.app";
const CADDY_URL = "https://github.com/caddyserver/caddy/releases/download";
const MAILPIT_REPO = "axllent/mailpit";
const CLOUDFLARED_REPO = "cloudflare/cloudflared";
const CACERT_URL = "https://curl.se/ca/cacert.pem";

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
 * Returns the bin directory within app data.
 */
function getBinDir(): string {
  return path.join(getAppDataDir(), "bin");
}

// === Platform Config ===

const PLATFORM_CONFIGS: Record<string, PlatformConfig> = {
  "darwin-arm64": {
    targetTriple: "aarch64-apple-darwin",
    phpSapi: "fpm",
    caddyAsset: "mac_arm64.tar.gz",
    mailpitAsset: "mailpit-darwin-arm64.tar.gz",
    cloudflaredAsset: "cloudflared-darwin-arm64.tgz",
    nodeArch: "arm64",
    nodePlatform: "darwin",
  },
  "darwin-x64": {
    targetTriple: "x86_64-apple-darwin",
    phpSapi: "fpm",
    caddyAsset: "mac_amd64.tar.gz",
    mailpitAsset: "mailpit-darwin-amd64.tar.gz",
    cloudflaredAsset: "cloudflared-darwin-amd64.tgz",
    nodeArch: "x64",
    nodePlatform: "darwin",
  },
  "win32-x64": {
    targetTriple: "x86_64-pc-windows-msvc",
    phpSapi: "cgi",
    caddyAsset: "windows_amd64.zip",
    mailpitAsset: "mailpit-windows-amd64.zip",
    cloudflaredAsset: "cloudflared-windows-amd64.exe",
    nodeArch: "x64",
    nodePlatform: "win",
  },
  "linux-x64": {
    targetTriple: "x86_64-unknown-linux-gnu",
    phpSapi: "fpm",
    caddyAsset: "linux_amd64.tar.gz",
    mailpitAsset: "mailpit-linux-amd64.tar.gz",
    cloudflaredAsset: "cloudflared-linux-amd64",
    nodeArch: "x64",
    nodePlatform: "linux",
  },
  "linux-arm64": {
    targetTriple: "aarch64-unknown-linux-gnu",
    phpSapi: "fpm",
    caddyAsset: "linux_arm64.tar.gz",
    mailpitAsset: "mailpit-linux-arm64.tar.gz",
    cloudflaredAsset: "cloudflared-linux-arm64",
    nodeArch: "arm64",
    nodePlatform: "linux",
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

async function fetchWithRetry(url: string, maxRetries = 3): Promise<Response> {
  const headers: Record<string, string> = {};
  if (url.includes("api.github.com") && process.env.GITHUB_TOKEN) {
    headers["Authorization"] = `token ${process.env.GITHUB_TOKEN}`;
  }

  for (let attempt = 1; attempt <= maxRetries; attempt++) {
    try {
      const res = await fetch(url, { headers });
      if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
      return res;
    } catch (err) {
      if (attempt === maxRetries) throw err;
      const delay = attempt * 5;
      console.warn(`  ⚠ Fetch failed (attempt ${attempt}/${maxRetries}), retrying in ${delay}s...`);
      await Bun.sleep(delay * 1000);
    }
  }

  throw new Error("unreachable");
}

async function fetchJson<T>(url: string): Promise<T> {
  const res = await fetchWithRetry(url);
  return res.json() as Promise<T>;
}

async function downloadFile(url: string, dest: string): Promise<void> {
  const res = await fetchWithRetry(url);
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
  if (process.env.CI) {
    console.log("  → Skipping Caddy capabilities (CI environment)");
    return;
  }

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
 * - Extracts to app_data_dir/bin/ (for runtime)
 * - Copies to resources/ (for Tauri bundling)
 * - On Linux, applies setcap for privileged port binding
 */
async function setupCaddy(
  config: PlatformConfig,
  binDir: string
): Promise<void> {
  const isZip = config.caddyAsset.endsWith(".zip");
  const binaryName = isZip ? "caddy.exe" : "caddy";
  const binaryPath = path.join(binDir, binaryName);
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
  const tempArchive = path.join(binDir, isZip ? "caddy-temp.zip" : "caddy-temp.tar.gz");

  console.log(`  ↓ Caddy ${CADDY_VERSION}...`);
  await downloadFile(url, tempArchive);

  try {
    console.log(`  → Extracting Caddy binary...`);

    if (!isZip) {
      const tarball = await Bun.file(tempArchive).bytes();
      await new Bun.Archive(tarball).extract(binDir);
      fs.renameSync(path.join(binDir, "caddy"), binaryPath);
      makeExecutable(binaryPath);
    } else {
      new AdmZip(tempArchive).extractAllTo(binDir, true);
      fs.renameSync(path.join(binDir, "caddy.exe"), binaryPath);
    }

    cleanupFiles(binDir, ["LICENSE", "README.md"]);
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
 * Downloads PHP archive to resources/ for Tauri bundling.
 * Automatically selects the latest non-EOL version.
 * Extraction is handled by the Rust app at first launch.
 */
async function setupPhp(): Promise<void> {
  const isWindows = process.platform === "win32";
  const archiveExt = isWindows ? "zip" : "tar.gz";

  // Fetch metadata to determine available versions
  const platform = process.platform === "darwin" ? "darwin" :
                   process.platform === "win32" ? "windows" : "linux";
  const arch = process.arch === "arm64" ? "arm64" : "x86_64";
  const metadata = await fetchJson<PhpMetadata>(
    `${BINARIES_URL}/metadata-php-${platform}-${arch}.json`
  );

  // Find the latest non-EOL version
  const availableVersions = Object.entries(metadata)
    .filter(([_, meta]) => meta && !meta.isEol)
    .map(([version]) => version)
    .sort((a, b) => {
      const [aMajor, aMinor] = a.split('.').map(Number);
      const [bMajor, bMinor] = b.split('.').map(Number);
      return bMajor - aMajor || bMinor - aMinor;
    });

  if (availableVersions.length === 0) {
    throw new Error("No active PHP versions found in metadata");
  }

  // Pick second-to-last stable version (more mature than latest)
  const phpVersion = availableVersions.length > 1
    ? availableVersions[1]
    : availableVersions[0];
  const versionMeta = metadata[phpVersion];
  assertDefined(versionMeta, `PHP ${phpVersion} not found in metadata`);

  const archiveName = `php-${phpVersion}.${archiveExt}`;
  const resourcePath = path.join(RESOURCES_DIR, archiveName);

  // Skip if archive already exists
  if (fs.existsSync(resourcePath)) {
    console.log(`  ✓ PHP ${phpVersion}`);
    return;
  }

  // Download archive to resources/
  console.log(`  ↓ PHP ${phpVersion}...`);
  await downloadFile(`${BINARIES_URL}/${versionMeta.filename}`, resourcePath);
  console.log(`  ✓ PHP ${phpVersion}`);
}


// === Composer Setup ===

/**
 * Downloads and extracts Composer.
 * - Extracts to app_data_dir/bin/ (for runtime)
 * - Copies to resources/ (for Tauri bundling)
 */
async function setupComposer(binDir: string): Promise<void> {
  const pharPath = path.join(binDir, "composer.phar");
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
  const tempArchive = path.join(binDir, "composer-temp.tar.gz");

  console.log(`  ↓ Composer ${metadata.latest}...`);
  await downloadFile(url, tempArchive);

  try {
    console.log(`  → Extracting Composer...`);
    const tarball = await Bun.file(tempArchive).bytes();
    await new Bun.Archive(tarball).extract(binDir);

    // Rename extracted "composer" to "composer.phar"
    const extractedPath = path.join(binDir, "composer");
    if (fs.existsSync(extractedPath)) {
      fs.renameSync(extractedPath, pharPath);
    }
  } finally {
    if (fs.existsSync(tempArchive)) fs.unlinkSync(tempArchive);
  }

  await Bun.write(resourcePath, Bun.file(pharPath));
  console.log(`  ✓ Composer ${metadata.latest}`);
}

// === Spin Shim Setup ===

/**
 * Builds and deploys the spin-shim binary.
 * - Builds via cargo build --release --bin spin-shim
 * - Copies to app_data_dir/bin/ (for runtime)
 * - Copies to resources/ (for Tauri bundling)
 */
async function setupSpinShim(binDir: string): Promise<void> {
  const isWindows = process.platform === "win32";
  const binaryName = isWindows ? "spin-shim.exe" : "spin-shim";
  const binaryPath = path.join(binDir, binaryName);
  const resourcePath = path.join(RESOURCES_DIR, binaryName);

  const { action } = determineSetupAction(binaryPath, resourcePath, "spin-shim");
  if (action === "skip") return;

  if (action === "archive-only") {
    await Bun.write(resourcePath, Bun.file(binaryPath));
    console.log("  ✓ spin-shim");
    return;
  }

  console.log("  → Building spin-shim...");

  const result = Bun.spawnSync(
    ["cargo", "build", "-p", "spin-shim", "--release"],
    {
      cwd: "src-tauri",
      stdio: ["inherit", "inherit", "inherit"],
    }
  );

  if (!result.success) {
    throw new Error("Failed to build spin-shim");
  }

  // Copy from target/release to bin_dir
  const builtPath = path.join("src-tauri", "target", "release", binaryName);
  await Bun.write(binaryPath, Bun.file(builtPath));

  if (!isWindows) {
    fs.chmodSync(binaryPath, 0o755);
  }

  // Copy to resources for bundling
  await Bun.write(resourcePath, Bun.file(binaryPath));

  console.log("  ✓ spin-shim");
}

// === Node.js Setup ===

/**
 * Fetches the SHA256 checksum for a Node.js version from nodejs.org.
 */
async function fetchNodeSHA256(version: string, filename: string): Promise<string> {
  const shasumsUrl = `https://nodejs.org/dist/v${version}/SHASUMS256.txt`;
  const response = await fetchWithRetry(shasumsUrl);

  const content = await response.text();
  for (const line of content.split('\n')) {
    if (line.includes(filename)) {
      const sha256 = line.split(/\s+/)[0];
      if (sha256) return sha256;
    }
  }

  throw new Error(`SHA256 not found for ${filename}`);
}

/**
 * Verifies the SHA256 checksum of a file.
 */
async function verifyChecksum(filePath: string, expectedSha256: string): Promise<void> {
  const fileBuffer = await Bun.file(filePath).arrayBuffer();
  const hashBuffer = crypto.createHash('sha256').update(Buffer.from(fileBuffer)).digest('hex');

  if (hashBuffer !== expectedSha256) {
    throw new Error(`SHA256 mismatch for ${filePath}: expected ${expectedSha256}, got ${hashBuffer}`);
  }
}

/**
 * Downloads Node.js LTS and saves to resources/ for Tauri bundling.
 * Extraction is handled by the Rust app at first launch.
 */
async function setupNode(config: PlatformConfig): Promise<void> {
  // 1. Fetch latest LTS from endoflife.date API
  const apiResponse = await fetchJson<EndOfLifeAPIResponse>(
    "https://endoflife.date/api/v1/products/nodejs"
  );

  // 2. Find latest active LTS version
  const ltsVersions = apiResponse.result.releases
    .filter(v => v.isLts && !v.isEol)
    .sort((a, b) => parseInt(b.name) - parseInt(a.name));

  if (ltsVersions.length === 0) {
    throw new Error("No active LTS Node.js versions found");
  }

  const latestLTS = ltsVersions[0];
  const version = latestLTS.latest.name;
  const major = latestLTS.name;

  // 3. Determine archive name and paths
  const isWindows = config.nodePlatform === "win";
  const ext = isWindows ? "zip" : "tar.gz";
  const archiveName = `node-v${version}-${config.nodePlatform}-${config.nodeArch}.${ext}`;
  const resourcePath = path.join(RESOURCES_DIR, `node-${major}.${ext}`);

  // 4. Check if already downloaded
  if (fs.existsSync(resourcePath)) {
    console.log(`  ✓ Node.js ${major} (${version})`);
    return;
  }

  // 5. Fetch SHA256 checksum
  const sha256 = await fetchNodeSHA256(version, archiveName);

  // 6. Download archive
  const url = `https://nodejs.org/dist/v${version}/${archiveName}`;
  console.log(`  ↓ Node.js ${major} (${version})...`);
  await downloadFile(url, resourcePath);

  // 7. Verify checksum
  await verifyChecksum(resourcePath, sha256);

  console.log(`  ✓ Node.js ${major} (${version})`);
}

// === CA Certificates Setup ===

/**
 * Downloads Mozilla CA certificates bundle.
 * - Saves to resources/ for Tauri bundling
 * - Will be merged with Spin Local CA at runtime
 */
async function setupCacert(): Promise<void> {
  const resourcePath = path.join(RESOURCES_DIR, "cacert.pem");

  if (fs.existsSync(resourcePath)) {
    console.log("  ✓ cacert.pem");
    return;
  }

  console.log("  ↓ cacert.pem (Mozilla CA)...");
  await downloadFile(CACERT_URL, resourcePath);
  console.log("  ✓ cacert.pem");
}

// === Mailpit Setup ===

/**
 * Downloads and extracts Mailpit binary from GitHub releases.
 * - Extracts to app_data_dir/bin/ (for runtime)
 * - Copies to resources/ (for Tauri bundling)
 */
async function setupMailpit(
  config: PlatformConfig,
  binDir: string
): Promise<void> {
  const isZip = config.mailpitAsset.endsWith(".zip");
  const binaryName = isZip ? "mailpit.exe" : "mailpit";
  const binaryPath = path.join(binDir, binaryName);
  const resourcePath = path.join(RESOURCES_DIR, binaryName);

  const { action } = determineSetupAction(binaryPath, resourcePath, "Mailpit");
  if (action === "skip") return;

  if (action === "archive-only") {
    await Bun.write(resourcePath, Bun.file(binaryPath));
    console.log("  ✓ Mailpit");
    return;
  }

  // Fetch latest release from GitHub API
  const releaseUrl = `https://api.github.com/repos/${MAILPIT_REPO}/releases/latest`;
  const release = await fetchJson<GitHubRelease>(releaseUrl);
  const version = release.tag_name.replace(/^v/, "");

  // Find matching asset
  const asset = release.assets.find((a) => a.name === config.mailpitAsset);
  if (!asset) {
    throw new Error(`Mailpit asset not found: ${config.mailpitAsset}`);
  }

  const tempArchive = path.join(binDir, isZip ? "mailpit-temp.zip" : "mailpit-temp.tar.gz");

  console.log(`  ↓ Mailpit ${version}...`);
  await downloadFile(asset.browser_download_url, tempArchive);

  try {
    console.log(`  → Extracting Mailpit binary...`);

    if (!isZip) {
      const tarball = await Bun.file(tempArchive).bytes();
      await new Bun.Archive(tarball).extract(binDir);
      makeExecutable(binaryPath);
    } else {
      new AdmZip(tempArchive).extractAllTo(binDir, true);
    }

    cleanupFiles(binDir, ["LICENSE", "README.md", "CHANGELOG.md"]);
  } finally {
    if (fs.existsSync(tempArchive)) fs.unlinkSync(tempArchive);
  }

  await Bun.write(resourcePath, Bun.file(binaryPath));
  console.log(`  ✓ Mailpit ${version}`);
}

// === Cloudflared Setup ===

/**
 * Downloads cloudflared binary from GitHub releases.
 * - macOS: .tgz archive → extract binary
 * - Linux/Windows: standalone binary (direct download)
 * - Copies to app_data_dir/bin/ (for runtime) and resources/ (for Tauri bundling)
 */
async function setupCloudflared(
  config: PlatformConfig,
  binDir: string
): Promise<void> {
  const isWindows = config.cloudflaredAsset.endsWith(".exe");
  const binaryName = isWindows ? "cloudflared.exe" : "cloudflared";
  const binaryPath = path.join(binDir, binaryName);
  const resourcePath = path.join(RESOURCES_DIR, binaryName);

  const { action } = determineSetupAction(binaryPath, resourcePath, "Cloudflared");
  if (action === "skip") return;

  if (action === "archive-only") {
    await Bun.write(resourcePath, Bun.file(binaryPath));
    console.log("  ✓ Cloudflared");
    return;
  }

  // Fetch latest release from GitHub API
  const releaseUrl = `https://api.github.com/repos/${CLOUDFLARED_REPO}/releases/latest`;
  const release = await fetchJson<GitHubRelease>(releaseUrl);
  const version = release.tag_name;

  // Find matching asset
  const asset = release.assets.find((a) => a.name === config.cloudflaredAsset);
  if (!asset) {
    throw new Error(`Cloudflared asset not found: ${config.cloudflaredAsset}`);
  }

  const isTgz = config.cloudflaredAsset.endsWith(".tgz");

  console.log(`  ↓ Cloudflared ${version}...`);

  if (isTgz) {
    // macOS: download .tgz and extract
    const tempArchive = path.join(binDir, "cloudflared-temp.tgz");
    await downloadFile(asset.browser_download_url, tempArchive);

    try {
      console.log(`  → Extracting Cloudflared binary...`);
      const tarball = await Bun.file(tempArchive).bytes();
      await new Bun.Archive(tarball).extract(binDir);
      makeExecutable(binaryPath);
    } finally {
      if (fs.existsSync(tempArchive)) fs.unlinkSync(tempArchive);
    }
  } else {
    // Linux/Windows: direct binary download
    await downloadFile(asset.browser_download_url, binaryPath);
    makeExecutable(binaryPath);
  }

  await Bun.write(resourcePath, Bun.file(binaryPath));
  console.log(`  ✓ Cloudflared ${version}`);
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

  const binDir = getBinDir();
  fs.mkdirSync(binDir, { recursive: true });
  fs.mkdirSync(RESOURCES_DIR, { recursive: true });

  console.log(
    `\n[Spin] Setting up binaries (${config.targetTriple})...\n`
  );
  console.log(`  Runtime:  ${binDir}`);
  console.log(`  Bundling: ${path.resolve(RESOURCES_DIR)}\n`);

  await setupCaddy(config, binDir);

  await setupCacert();

  await setupMailpit(config, binDir);

  await setupCloudflared(config, binDir);

  await setupPhp();

  await setupComposer(binDir);

  await setupNode(config);

  await setupSpinShim(binDir);

  console.log("\n[Spin] Ready!\n");
}

main().catch((err: Error) => {
  console.error(`[!] ${err.message}`);
  process.exit(1);
});
