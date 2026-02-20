#!/usr/bin/env bun
/**
 * Downloads and sets up binaries into resources/ for Tauri bundling.
 * The Rust app extracts them to app_data_dir/bin/ at boot via extract_bundled_binary().
 */

import fs from "fs";
import os from "os";
import path from "path";
import AdmZip from "adm-zip";
import type {
  PlatformConfig,
  PhpMetadata,
  ComposerMetadata,
  NodeDistEntry,
  GitHubRelease,
} from "./types/index.js";
import { assertDefined } from "./types/index.js";
import crypto from "crypto";

// === Constants ===

const RESOURCES_DIR = "src-tauri/resources";
const CADDY_VERSION = "2.10.2";

const BINARIES_URL = "https://binaries.fadogen.app";
const CADDY_URL = "https://github.com/caddyserver/caddy/releases/download";
const MAILPIT_REPO = "axllent/mailpit";
const CLOUDFLARED_REPO = "cloudflare/cloudflared";
const CACERT_URL = "https://curl.se/ca/cacert.pem";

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

function shouldSetup(resourcePath: string, label: string): boolean {
  if (fs.existsSync(resourcePath)) {
    console.log(`  ✓ ${label}`);
    return false;
  }
  return true;
}

function makeExecutable(filePath: string): void {
  if (process.platform !== "win32") {
    fs.chmodSync(filePath, 0o755);
  }
}

async function extractArchive(archivePath: string, destDir: string): Promise<void> {
  if (archivePath.endsWith(".zip")) {
    new AdmZip(archivePath).extractAllTo(destDir, true);
  } else {
    const tarball = await Bun.file(archivePath).bytes();
    await new Bun.Archive(tarball).extract(destDir);
  }
}

async function downloadAndExtractBinary(
  url: string,
  archiveName: string,
  binaryName: string,
  resourcePath: string,
  label: string,
): Promise<void> {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), `${label.toLowerCase()}-`));
  const tempArchive = path.join(tempDir, archiveName);

  await downloadFile(url, tempArchive);

  try {
    console.log(`  → Extracting ${label} binary...`);
    await extractArchive(tempArchive, tempDir);

    const extractedBinary = path.join(tempDir, binaryName);
    makeExecutable(extractedBinary);
    await Bun.write(resourcePath, Bun.file(extractedBinary));
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
}

async function fetchWithRetry(url: string, maxRetries = 3): Promise<Response> {
  const headers: Record<string, string> = {};
  if (url.includes("api.github.com") && process.env.GITHUB_TOKEN) {
    headers["Authorization"] = `token ${process.env.GITHUB_TOKEN}`;
  }

  for (let attempt = 1; attempt < maxRetries; attempt++) {
    try {
      const res = await fetch(url, { headers });
      if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
      return res;
    } catch {
      const delay = attempt * 5;
      console.warn(`  ⚠ Fetch failed (attempt ${attempt}/${maxRetries}), retrying in ${delay}s...`);
      await Bun.sleep(delay * 1000);
    }
  }

  const res = await fetch(url, { headers });
  if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
  return res;
}

async function fetchJson<T>(url: string): Promise<T> {
  const res = await fetchWithRetry(url);
  return res.json() as Promise<T>;
}

async function downloadFile(url: string, dest: string): Promise<void> {
  const res = await fetchWithRetry(url);
  await Bun.write(dest, await res.arrayBuffer());
}

// === Caddy Setup ===

/**
 * Downloads and extracts Caddy binary to resources/ for Tauri bundling.
 */
async function setupCaddy(config: PlatformConfig): Promise<void> {
  const isZip = config.caddyAsset.endsWith(".zip");
  const binaryName = isZip ? "caddy.exe" : "caddy";
  const resourcePath = path.join(RESOURCES_DIR, binaryName);

  if (!shouldSetup(resourcePath, `Caddy ${CADDY_VERSION}`)) return;

  const url = `${CADDY_URL}/v${CADDY_VERSION}/caddy_${CADDY_VERSION}_${config.caddyAsset}`;
  const archiveName = isZip ? "caddy.zip" : "caddy.tar.gz";

  console.log(`  ↓ Caddy ${CADDY_VERSION}...`);
  await downloadAndExtractBinary(url, archiveName, binaryName, resourcePath, "Caddy");
  console.log(`  ✓ Caddy ${CADDY_VERSION}`);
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
  const platform =
    process.platform === "darwin" ? "darwin" : process.platform === "win32" ? "windows" : "linux";
  const arch = process.arch === "arm64" ? "arm64" : "x86_64";
  const metadata = await fetchJson<PhpMetadata>(
    `${BINARIES_URL}/metadata-php-${platform}-${arch}.json`,
  );

  const availableVersions = Object.entries(metadata)
    .filter(([_, meta]) => meta && !meta.isEol)
    .map(([version]) => version)
    .sort((a, b) => {
      const [aMajor, aMinor] = a.split(".").map(Number);
      const [bMajor, bMinor] = b.split(".").map(Number);
      return bMajor - aMajor || bMinor - aMinor;
    });

  if (availableVersions.length === 0) {
    throw new Error("No active PHP versions found in metadata");
  }

  // Prefer second-to-last stable version (more mature than latest)
  const phpVersion = availableVersions.length > 1 ? availableVersions[1] : availableVersions[0];
  const versionMeta = metadata[phpVersion];
  assertDefined(versionMeta, `PHP ${phpVersion} not found in metadata`);

  const archiveName = `php-${phpVersion}.${archiveExt}`;
  const resourcePath = path.join(RESOURCES_DIR, archiveName);

  if (!shouldSetup(resourcePath, `PHP ${phpVersion}`)) return;

  console.log(`  ↓ PHP ${phpVersion}...`);
  await downloadFile(`${BINARIES_URL}/${versionMeta.filename}`, resourcePath);
  console.log(`  ✓ PHP ${phpVersion}`);
}

// === Composer Setup ===

/**
 * Downloads and extracts Composer to resources/ for Tauri bundling.
 */
async function setupComposer(): Promise<void> {
  const resourcePath = path.join(RESOURCES_DIR, "composer.phar");

  if (!shouldSetup(resourcePath, "Composer")) return;

  const metadata = await fetchJson<ComposerMetadata>(`${BINARIES_URL}/metadata-composer.json`);
  const url = `${BINARIES_URL}/${metadata.filename}`;

  console.log(`  ↓ Composer ${metadata.latest}...`);
  await downloadAndExtractBinary(url, "composer.tar.gz", "composer", resourcePath, "Composer");
  console.log(`  ✓ Composer ${metadata.latest}`);
}

// === Spin Shim Setup ===

/**
 * Builds spin-shim and copies to resources/ for Tauri bundling.
 */
async function setupSpinShim(): Promise<void> {
  const isWindows = process.platform === "win32";
  const binaryName = isWindows ? "spin-shim.exe" : "spin-shim";
  const resourcePath = path.join(RESOURCES_DIR, binaryName);

  if (!shouldSetup(resourcePath, "spin-shim")) return;

  console.log("  → Building spin-shim...");

  const result = Bun.spawnSync(["cargo", "build", "-p", "spin-shim", "--release"], {
    cwd: "src-tauri",
    stdio: ["inherit", "inherit", "inherit"],
  });

  if (!result.success) {
    throw new Error("Failed to build spin-shim");
  }

  const builtPath = path.join("src-tauri", "target", "release", binaryName);
  await Bun.write(resourcePath, Bun.file(builtPath));
  makeExecutable(resourcePath);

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
  for (const line of content.split("\n")) {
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
  const hashBuffer = crypto.createHash("sha256").update(Buffer.from(fileBuffer)).digest("hex");

  if (hashBuffer !== expectedSha256) {
    throw new Error(
      `SHA256 mismatch for ${filePath}: expected ${expectedSha256}, got ${hashBuffer}`,
    );
  }
}

/**
 * Downloads Node.js LTS and saves to resources/ for Tauri bundling.
 * Extraction is handled by the Rust app at first launch.
 */
async function setupNode(config: PlatformConfig): Promise<void> {
  const distIndex = await fetchJson<NodeDistEntry[]>("https://nodejs.org/dist/index.json");

  // Index is sorted newest-first; first LTS entry is the latest LTS
  const latestLTS = distIndex.find((entry) => entry.lts !== false);
  if (!latestLTS) {
    throw new Error("No LTS Node.js version found");
  }

  const version = latestLTS.version.replace(/^v/, "");
  const major = version.split(".")[0];

  const isWindows = config.nodePlatform === "win";
  const ext = isWindows ? "zip" : "tar.gz";
  const archiveName = `node-v${version}-${config.nodePlatform}-${config.nodeArch}.${ext}`;
  const resourcePath = path.join(RESOURCES_DIR, `node-${major}.${ext}`);

  if (!shouldSetup(resourcePath, `Node.js ${major} (${version})`)) return;

  const sha256 = await fetchNodeSHA256(version, archiveName);

  const url = `https://nodejs.org/dist/v${version}/${archiveName}`;
  console.log(`  ↓ Node.js ${major} (${version})...`);
  await downloadFile(url, resourcePath);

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

  if (!shouldSetup(resourcePath, "cacert.pem")) return;

  console.log("  ↓ cacert.pem (Mozilla CA)...");
  await downloadFile(CACERT_URL, resourcePath);
  console.log("  ✓ cacert.pem");
}

// === Mailpit Setup ===

/**
 * Downloads and extracts Mailpit binary to resources/ for Tauri bundling.
 */
async function setupMailpit(config: PlatformConfig): Promise<void> {
  const isZip = config.mailpitAsset.endsWith(".zip");
  const binaryName = isZip ? "mailpit.exe" : "mailpit";
  const resourcePath = path.join(RESOURCES_DIR, binaryName);

  if (!shouldSetup(resourcePath, "Mailpit")) return;

  const release = await fetchJson<GitHubRelease>(
    `https://api.github.com/repos/${MAILPIT_REPO}/releases/latest`,
  );
  const version = release.tag_name.replace(/^v/, "");
  const asset = release.assets.find((a) => a.name === config.mailpitAsset);
  if (!asset) {
    throw new Error(`Mailpit asset not found: ${config.mailpitAsset}`);
  }

  const archiveName = isZip ? "mailpit.zip" : "mailpit.tar.gz";

  console.log(`  ↓ Mailpit ${version}...`);
  await downloadAndExtractBinary(
    asset.browser_download_url,
    archiveName,
    binaryName,
    resourcePath,
    "Mailpit",
  );
  console.log(`  ✓ Mailpit ${version}`);
}

// === Cloudflared Setup ===

/**
 * Downloads cloudflared binary to resources/ for Tauri bundling.
 * macOS uses a .tgz archive; Linux/Windows are standalone binaries.
 */
async function setupCloudflared(config: PlatformConfig): Promise<void> {
  const isWindows = config.cloudflaredAsset.endsWith(".exe");
  const binaryName = isWindows ? "cloudflared.exe" : "cloudflared";
  const resourcePath = path.join(RESOURCES_DIR, binaryName);

  if (!shouldSetup(resourcePath, "Cloudflared")) return;

  const release = await fetchJson<GitHubRelease>(
    `https://api.github.com/repos/${CLOUDFLARED_REPO}/releases/latest`,
  );
  const version = release.tag_name;
  const asset = release.assets.find((a) => a.name === config.cloudflaredAsset);
  if (!asset) {
    throw new Error(`Cloudflared asset not found: ${config.cloudflaredAsset}`);
  }

  console.log(`  ↓ Cloudflared ${version}...`);

  if (config.cloudflaredAsset.endsWith(".tgz")) {
    await downloadAndExtractBinary(
      asset.browser_download_url,
      "cloudflared.tgz",
      binaryName,
      resourcePath,
      "Cloudflared",
    );
  } else {
    await downloadFile(asset.browser_download_url, resourcePath);
    makeExecutable(resourcePath);
  }

  console.log(`  ✓ Cloudflared ${version}`);
}

// === Main ===

async function main(): Promise<void> {
  const config = getPlatformConfig();
  if (!config) {
    console.warn(`[!] Unsupported platform: ${process.platform}/${process.arch}`);
    console.warn("[!] Binary setup skipped - manual setup required\n");
    return;
  }

  fs.mkdirSync(RESOURCES_DIR, { recursive: true });

  console.log(`\n[Spin] Setting up binaries (${config.targetTriple})...\n`);
  console.log(`  Resources: ${path.resolve(RESOURCES_DIR)}\n`);

  await setupCaddy(config);
  await setupCacert();
  await setupMailpit(config);
  await setupCloudflared(config);
  await setupPhp();
  await setupComposer();
  await setupNode(config);
  await setupSpinShim();

  console.log("\n[Spin] Ready!\n");
}

main().catch((err: Error) => {
  console.error(`[!] ${err.message}`);
  process.exit(1);
});
