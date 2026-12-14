#!/usr/bin/env bun
/**
 * Downloads and sets up binaries into resources/ for Tauri bundling.
 * The Rust app extracts them to app_data_dir/bin/ at boot via extract_bundled_binary().
 * The license text of each third-party binary goes to resources/licenses/.
 */

import fs from "fs";
import os from "os";
import path from "path";
import AdmZip from "adm-zip";
import type {
  PlatformConfig,
  PhpMetadata,
  ComposerMetadata,
  GitHubRelease,
  GitHubAsset,
  Checksum,
} from "./types/index.js";
import { assertDefined } from "./types/index.js";
import { bundledLicensePath, copyArchiveLicense, writeLicenseText } from "./bundled-licenses.js";
import { selectSteps, type SetupStep } from "./setup-selection.js";
import BUNDLED_VERSIONS from "../bundled-versions.json" with { type: "json" };

// === Constants ===

const RESOURCES_DIR = "src-tauri/resources";

// Records which version each resource was set up with. The Tauri resource
// globs in tauri.conf.json never match this dotfile, so it is not bundled.
const VERSIONS_MANIFEST = path.join(RESOURCES_DIR, ".versions.json");

// Caddy, Mailpit and cloudflared are pinned to a full release so a release
// builds the same artifacts on every platform of the matrix, at any point in
// time. PHP pins its minor. The pins live in bundled-versions.json, which
// src-tauri/build.rs also reads so the container images follow the same
// releases. Composer has no pin: binaries.fadogen.app publishes a single
// Composer release and removes the previous one, and the app installs and
// updates to that same release at runtime, so a pin could only lag behind the
// server and fail the build once it moves on.
const CADDY_VERSION = BUNDLED_VERSIONS.caddy;
const MAILPIT_VERSION = BUNDLED_VERSIONS.mailpit;
const CLOUDFLARED_VERSION = BUNDLED_VERSIONS.cloudflared;
const PHP_VERSION = BUNDLED_VERSIONS.php;

const BINARIES_URL = "https://binaries.fadogen.app";
const CADDY_URL = "https://github.com/caddyserver/caddy/releases/download";
const MAILPIT_REPO = "axllent/mailpit";
const CLOUDFLARED_REPO = "cloudflare/cloudflared";
// cloudflared ships as a bare binary, so its license comes from the source
// tree at the pinned tag.
const CLOUDFLARED_LICENSE_URL = `https://raw.githubusercontent.com/${CLOUDFLARED_REPO}/${CLOUDFLARED_VERSION}/LICENSE`;
const CACERT_URL = "https://curl.se/ca/cacert.pem";

// === Platform Config ===

const PLATFORM_CONFIGS: Record<string, PlatformConfig> = {
  "darwin-arm64": {
    targetTriple: "aarch64-apple-darwin",
    phpSapi: "fpm",
    caddyAsset: "mac_arm64.tar.gz",
    mailpitAsset: "mailpit-darwin-arm64.tar.gz",
    cloudflaredAsset: "cloudflared-darwin-arm64.tgz",
  },
  "win32-x64": {
    targetTriple: "x86_64-pc-windows-msvc",
    phpSapi: "cgi",
    caddyAsset: "windows_amd64.zip",
    mailpitAsset: "mailpit-windows-amd64.zip",
    cloudflaredAsset: "cloudflared-windows-amd64.exe",
  },
  // cloudflared publishes no Windows Arm64 build: the x64 one runs there
  // under the emulation of Windows on Arm.
  "win32-arm64": {
    targetTriple: "aarch64-pc-windows-msvc",
    phpSapi: "cgi",
    caddyAsset: "windows_arm64.zip",
    mailpitAsset: "mailpit-windows-arm64.zip",
    cloudflaredAsset: "cloudflared-windows-amd64.exe",
  },
  "linux-x64": {
    targetTriple: "x86_64-unknown-linux-gnu",
    phpSapi: "fpm",
    caddyAsset: "linux_amd64.tar.gz",
    mailpitAsset: "mailpit-linux-amd64.tar.gz",
    cloudflaredAsset: "cloudflared-linux-amd64",
  },
  "linux-arm64": {
    targetTriple: "aarch64-unknown-linux-gnu",
    phpSapi: "fpm",
    caddyAsset: "linux_arm64.tar.gz",
    mailpitAsset: "mailpit-linux-arm64.tar.gz",
    cloudflaredAsset: "cloudflared-linux-arm64",
  },
};

function getPlatformConfig(): PlatformConfig | null {
  const key = `${process.platform}-${process.arch}`;
  return PLATFORM_CONFIGS[key] ?? null;
}

// === Helpers ===

type VersionsManifest = Record<string, string>;

function readVersionsManifest(): VersionsManifest {
  if (!fs.existsSync(VERSIONS_MANIFEST)) return {};
  const parsed: unknown = JSON.parse(fs.readFileSync(VERSIONS_MANIFEST, "utf8"));
  const manifest: VersionsManifest = {};
  if (typeof parsed === "object" && parsed !== null) {
    for (const [key, value] of Object.entries(parsed)) {
      if (typeof value === "string") manifest[key] = value;
    }
  }
  return manifest;
}

function writeVersionsManifest(manifest: VersionsManifest): void {
  fs.writeFileSync(VERSIONS_MANIFEST, `${JSON.stringify(manifest, null, 2)}\n`);
}

/**
 * Decides whether a resource must be (re)downloaded. A present file is not
 * enough: on a checkout populated by an earlier run, a pin bump must replace
 * the stale file, so the version recorded at setup time is compared with the
 * pinned one. A file this script did not record, and an empty file whatever
 * the manifest says, such as the stand-ins scripts/prerequisites.sh leaves for
 * cargo, is always replaced. A binary
 * bundled with its license text is set up again when that text is missing,
 * since both come from the same release.
 */
function shouldSetup(
  resourcePath: string,
  label: string,
  version: string,
  licensePath?: string,
): boolean {
  if (!fs.existsSync(resourcePath) || fs.statSync(resourcePath).size === 0) return true;
  if (readVersionsManifest()[path.basename(resourcePath)] !== version) {
    console.log(`  ↻ ${label} (replacing outdated resource)`);
    return true;
  }
  if (licensePath !== undefined && !fs.existsSync(licensePath)) {
    console.log(`  ↻ ${label} (license text missing)`);
    return true;
  }
  console.log(`  ✓ ${label}`);
  return false;
}

/** Records the version a resource was just set up with, for the next run. */
function recordVersion(resourcePath: string, version: string): void {
  const manifest = readVersionsManifest();
  manifest[path.basename(resourcePath)] = version;
  writeVersionsManifest(manifest);
}

/**
 * Removes resources left behind by a previous pin whose file name differed
 * (a PHP minor bump changes the archive name), so a stale archive is never
 * bundled next to the current one.
 */
function removeStaleResources(pattern: RegExp, keep: string): void {
  const manifest = readVersionsManifest();
  let changed = false;
  for (const entry of fs.readdirSync(RESOURCES_DIR)) {
    if (entry === keep || !pattern.test(entry)) continue;
    console.log(`  ✗ ${entry} (removing stale resource)`);
    fs.rmSync(path.join(RESOURCES_DIR, entry), { force: true });
    delete manifest[entry];
    changed = true;
  }
  if (changed) writeVersionsManifest(manifest);
}

function makeExecutable(filePath: string): void {
  if (process.platform !== "win32") {
    fs.chmodSync(filePath, 0o755);
  }
}

/**
 * Verifies a downloaded file against its expected checksum.
 * Deletes the file and throws on mismatch so a corrupted or tampered
 * artifact can never end up signed and bundled.
 */
async function verifyChecksum(filePath: string, checksum: Checksum, label: string): Promise<void> {
  const hasher = new Bun.CryptoHasher(checksum.algorithm);
  hasher.update(await Bun.file(filePath).bytes());
  const actual = hasher.digest("hex");
  if (actual !== checksum.hex.toLowerCase()) {
    fs.rmSync(filePath, { force: true });
    throw new Error(
      `${label}: ${checksum.algorithm} mismatch (expected ${checksum.hex}, got ${actual})`,
    );
  }
}

/** Extracts the sha256 checksum from a GitHub release asset digest. */
function checksumFromDigest(asset: GitHubAsset, label: string): Checksum {
  const hex = asset.digest?.match(/^sha256:([0-9a-f]{64})$/)?.[1];
  if (!hex) {
    throw new Error(`${label}: no sha256 digest published for ${asset.name}`);
  }
  return { algorithm: "sha256", hex };
}

async function extractArchive(archivePath: string, destDir: string): Promise<void> {
  if (archivePath.endsWith(".zip")) {
    new AdmZip(archivePath).extractAllTo(destDir, true);
  } else {
    const tarball = await Bun.file(archivePath).bytes();
    await new Bun.Archive(tarball).extract(destDir);
  }
}

/**
 * Downloads an archive and copies its binary to `resourcePath`. With a
 * `licensePath`, the LICENSE shipped next to the binary is copied there first,
 * and its absence fails the setup before the binary is written.
 */
async function downloadAndExtractBinary(
  url: string,
  archiveName: string,
  binaryName: string,
  resourcePath: string,
  label: string,
  checksum: Checksum,
  licensePath?: string,
): Promise<void> {
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), `${label.toLowerCase()}-`));
  const tempArchive = path.join(tempDir, archiveName);

  await downloadFile(url, tempArchive, checksum, label);

  try {
    console.log(`  → Extracting ${label} binary...`);
    await extractArchive(tempArchive, tempDir);

    if (licensePath !== undefined) {
      copyArchiveLicense(tempDir, licensePath, label);
    }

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

async function downloadFile(
  url: string,
  dest: string,
  checksum: Checksum,
  label: string,
): Promise<void> {
  const res = await fetchWithRetry(url);
  await Bun.write(dest, await res.arrayBuffer());
  await verifyChecksum(dest, checksum, label);
}

// === Caddy Setup ===

/**
 * Fetches the expected checksum for a Caddy release asset from the
 * sha512 checksums.txt published alongside the release.
 */
async function fetchCaddyChecksum(assetFileName: string): Promise<Checksum> {
  const url = `${CADDY_URL}/v${CADDY_VERSION}/caddy_${CADDY_VERSION}_checksums.txt`;
  const text = await (await fetchWithRetry(url)).text();
  for (const line of text.split("\n")) {
    const [hex, name] = line.trim().split(/\s+/);
    if (name === assetFileName && hex && /^[0-9a-f]{128}$/.test(hex)) {
      return { algorithm: "sha512", hex };
    }
  }
  throw new Error(`Caddy: checksum not found for ${assetFileName}`);
}

/**
 * Downloads and extracts Caddy binary to resources/ for Tauri bundling.
 */
async function setupCaddy(config: PlatformConfig): Promise<void> {
  const isZip = config.caddyAsset.endsWith(".zip");
  const binaryName = isZip ? "caddy.exe" : "caddy";
  const resourcePath = path.join(RESOURCES_DIR, binaryName);
  const licensePath = bundledLicensePath(RESOURCES_DIR, "caddy");

  if (!shouldSetup(resourcePath, `Caddy ${CADDY_VERSION}`, CADDY_VERSION, licensePath)) return;

  const assetFileName = `caddy_${CADDY_VERSION}_${config.caddyAsset}`;
  const url = `${CADDY_URL}/v${CADDY_VERSION}/${assetFileName}`;
  const archiveName = isZip ? "caddy.zip" : "caddy.tar.gz";
  const checksum = await fetchCaddyChecksum(assetFileName);

  console.log(`  ↓ Caddy ${CADDY_VERSION}...`);
  await downloadAndExtractBinary(
    url,
    archiveName,
    binaryName,
    resourcePath,
    "Caddy",
    checksum,
    licensePath,
  );
  recordVersion(resourcePath, CADDY_VERSION);
  console.log(`  ✓ Caddy ${CADDY_VERSION}`);
}

// === PHP Setup (all platforms) ===

/**
 * Downloads PHP archive to resources/ for Tauri bundling.
 * The bundled minor version is pinned; the patch level comes from the
 * metadata server (which only serves the latest patch per minor).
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

  const phpVersion = PHP_VERSION;
  const versionMeta = metadata[phpVersion];
  assertDefined(versionMeta, `PHP ${phpVersion} not found in metadata`);
  if (versionMeta.isEol) {
    throw new Error(`PHP ${phpVersion} is end-of-life, bump PHP_VERSION`);
  }

  const archiveName = `php-${phpVersion}.${archiveExt}`;
  const resourcePath = path.join(RESOURCES_DIR, archiveName);

  // php-ci.placeholder is the stand-in scripts/prerequisites.sh leaves for the
  // bundle glob until an archive is there, and goes with the stale archives,
  // once the current one is in place: a failed download keeps the glob
  // matched.
  const stale = /^php-(\d+\.\d+\.(tar\.gz|zip)|ci\.placeholder)$/;

  // The archive digest identifies the resource: a rebuild of the same patch
  // replaces it.
  if (!shouldSetup(resourcePath, `PHP ${versionMeta.latest}`, versionMeta.sha256)) {
    removeStaleResources(stale, archiveName);
    return;
  }

  console.log(`  ↓ PHP ${versionMeta.latest}...`);
  await downloadFile(
    `${BINARIES_URL}/${versionMeta.filename}`,
    resourcePath,
    { algorithm: "sha256", hex: versionMeta.sha256 },
    "PHP",
  );
  recordVersion(resourcePath, versionMeta.sha256);
  removeStaleResources(stale, archiveName);
  console.log(`  ✓ PHP ${versionMeta.latest}`);
}

// === Composer Setup ===

/**
 * Reads the Composer metadata document, refusing one that does not name a
 * release, a single file of the server and its sha256 digest.
 */
function parseComposerMetadata(raw: unknown): ComposerMetadata {
  if (typeof raw !== "object" || raw === null) {
    throw new Error("Composer: the metadata is not an object");
  }
  const { latest, filename, sha256 } = raw as Record<string, unknown>;
  if (typeof latest !== "string" || !/^\d+\.\d+\.\d+$/.test(latest)) {
    throw new Error(`Composer: the metadata names no release (${String(latest)})`);
  }
  if (typeof filename !== "string" || !/^[\w.-]+$/.test(filename) || filename.startsWith(".")) {
    throw new Error(`Composer: the metadata names no archive (${String(filename)})`);
  }
  if (typeof sha256 !== "string" || !/^[0-9a-f]{64}$/.test(sha256)) {
    throw new Error(`Composer: the metadata carries no sha256 digest for ${filename}`);
  }
  return { latest, filename, sha256 };
}

/**
 * Downloads and extracts Composer to resources/ for Tauri bundling. The
 * release is the one the metadata server publishes, which is also the one the
 * app installs at runtime; a resource set up from an earlier release is
 * replaced.
 */
async function setupComposer(): Promise<void> {
  const resourcePath = path.join(RESOURCES_DIR, "composer.phar");
  const metadata = parseComposerMetadata(
    await fetchJson<unknown>(`${BINARIES_URL}/metadata-composer.json`),
  );

  if (!shouldSetup(resourcePath, `Composer ${metadata.latest}`, metadata.latest)) return;

  console.log(`  ↓ Composer ${metadata.latest}...`);
  await downloadAndExtractBinary(
    `${BINARIES_URL}/${metadata.filename}`,
    "composer.tar.gz",
    "composer",
    resourcePath,
    "Composer",
    { algorithm: "sha256", hex: metadata.sha256 },
  );
  recordVersion(resourcePath, metadata.latest);
  console.log(`  ✓ Composer ${metadata.latest}`);
}

// === Fadogen Shim Setup ===

/**
 * Builds fadogen-shim and copies it to resources/ for Tauri bundling. Cargo
 * runs every time and rebuilds only when the crate changed, so an edit to the
 * shim always reaches the bundled copy; the copy is rewritten only when the
 * build differs from it.
 */
async function setupFadogenShim(): Promise<void> {
  const isWindows = process.platform === "win32";
  const binaryName = isWindows ? "fadogen-shim.exe" : "fadogen-shim";
  const resourcePath = path.join(RESOURCES_DIR, binaryName);

  const result = Bun.spawnSync(["cargo", "build", "-p", "fadogen-shim", "--release"], {
    cwd: "src-tauri",
    stdio: ["inherit", "inherit", "inherit"],
  });

  if (!result.success) {
    throw new Error("Failed to build fadogen-shim");
  }

  const built = fs.readFileSync(path.join("src-tauri", "target", "release", binaryName));
  if (fs.existsSync(resourcePath) && built.equals(fs.readFileSync(resourcePath))) {
    console.log("  ✓ fadogen-shim");
    return;
  }
  fs.writeFileSync(resourcePath, built);
  makeExecutable(resourcePath);

  console.log("  ↻ fadogen-shim (rebuilt)");
}

// === CA Certificates Setup ===

/**
 * Downloads Mozilla CA certificates bundle.
 * - Saves to resources/ for Tauri bundling
 * - Will be merged with Fadogen Local CA at runtime
 */
async function setupCacert(): Promise<void> {
  const resourcePath = path.join(RESOURCES_DIR, "cacert.pem");

  // curl.se publishes no version of the bundle: its digest stands for one.
  const sha256File = await (await fetchWithRetry(`${CACERT_URL}.sha256`)).text();
  const hex = sha256File.trim().split(/\s+/)[0];
  if (!hex || !/^[0-9a-f]{64}$/.test(hex)) {
    throw new Error("cacert.pem: invalid sha256 file from curl.se");
  }

  if (!shouldSetup(resourcePath, "cacert.pem", hex)) return;

  console.log("  ↓ cacert.pem (Mozilla CA)...");
  await downloadFile(CACERT_URL, resourcePath, { algorithm: "sha256", hex }, "cacert.pem");
  recordVersion(resourcePath, hex);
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
  const licensePath = bundledLicensePath(RESOURCES_DIR, "mailpit");

  const version = MAILPIT_VERSION.replace(/^v/, "");

  if (!shouldSetup(resourcePath, `Mailpit ${version}`, MAILPIT_VERSION, licensePath)) return;

  const release = await fetchJson<GitHubRelease>(
    `https://api.github.com/repos/${MAILPIT_REPO}/releases/tags/${MAILPIT_VERSION}`,
  );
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
    checksumFromDigest(asset, "Mailpit"),
    licensePath,
  );
  recordVersion(resourcePath, MAILPIT_VERSION);
  console.log(`  ✓ Mailpit ${version}`);
}

// === Cloudflared Setup ===

/**
 * Downloads cloudflared binary to resources/ for Tauri bundling.
 * macOS uses a .tgz archive; Linux/Windows are standalone binaries. Neither
 * carries a license, so the text is fetched from the source at the pinned tag.
 */
async function setupCloudflared(config: PlatformConfig): Promise<void> {
  const isWindows = config.cloudflaredAsset.endsWith(".exe");
  const binaryName = isWindows ? "cloudflared.exe" : "cloudflared";
  const resourcePath = path.join(RESOURCES_DIR, binaryName);
  const licensePath = bundledLicensePath(RESOURCES_DIR, "cloudflared");

  const version = CLOUDFLARED_VERSION;

  if (!shouldSetup(resourcePath, `Cloudflared ${version}`, CLOUDFLARED_VERSION, licensePath)) {
    return;
  }

  const release = await fetchJson<GitHubRelease>(
    `https://api.github.com/repos/${CLOUDFLARED_REPO}/releases/tags/${CLOUDFLARED_VERSION}`,
  );
  const asset = release.assets.find((a) => a.name === config.cloudflaredAsset);
  if (!asset) {
    throw new Error(`Cloudflared asset not found: ${config.cloudflaredAsset}`);
  }

  console.log(`  ↓ Cloudflared ${version}...`);

  const licenseText = await (await fetchWithRetry(CLOUDFLARED_LICENSE_URL)).text();
  writeLicenseText(licenseText, licensePath, "Cloudflared");

  const checksum = checksumFromDigest(asset, "Cloudflared");

  if (config.cloudflaredAsset.endsWith(".tgz")) {
    await downloadAndExtractBinary(
      asset.browser_download_url,
      "cloudflared.tgz",
      binaryName,
      resourcePath,
      "Cloudflared",
      checksum,
    );
  } else {
    await downloadFile(asset.browser_download_url, resourcePath, checksum, "Cloudflared");
    makeExecutable(resourcePath);
  }

  recordVersion(resourcePath, CLOUDFLARED_VERSION);
  console.log(`  ✓ Cloudflared ${version}`);
}

// === Main ===

async function main(): Promise<void> {
  const steps = selectSteps(process.argv.slice(2));
  const config = getPlatformConfig();
  if (!config) {
    console.warn(`[!] Unsupported platform: ${process.platform}/${process.arch}`);
    console.warn("[!] Binary setup skipped - manual setup required\n");
    return;
  }

  fs.mkdirSync(RESOURCES_DIR, { recursive: true });

  console.log(`\n[Fadogen] Setting up binaries (${config.targetTriple})...\n`);
  console.log(`  Resources: ${path.resolve(RESOURCES_DIR)}\n`);

  const setups: Record<SetupStep, () => Promise<void>> = {
    caddy: () => setupCaddy(config),
    cacert: setupCacert,
    mailpit: () => setupMailpit(config),
    cloudflared: () => setupCloudflared(config),
    php: setupPhp,
    composer: setupComposer,
    "fadogen-shim": setupFadogenShim,
  };
  for (const step of steps) {
    await setups[step]();
  }

  console.log("\n[Fadogen] Ready!\n");
}

main().catch((err: Error) => {
  console.error(`[!] ${err.message}`);
  process.exit(1);
});
