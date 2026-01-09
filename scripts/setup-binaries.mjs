#!/usr/bin/env node
/**
 * Downloads Caddy and PHP binaries for development.
 * Runs automatically via beforeDevCommand.
 *
 * Architecture (unified across platforms):
 * - PHP 8.4: archive (extracted at first launch) → resources/
 *   - macOS/Linux: tar.gz from binaries.fadogen.app
 *   - Windows: zip created from windows.php.net download
 * - Caddy: sidecar (all platforms) → binaries/
 */

import fs from "fs";
import path from "path";
import { pipeline } from "stream/promises";
import { createWriteStream } from "fs";
import { x as extractTar } from "tar";
import AdmZip from "adm-zip";

const BINARIES_DIR = "src-tauri/binaries";
const RESOURCES_DIR = "src-tauri/resources";
const CADDY_VERSION = "2.10.2";
const BUNDLED_PHP_VERSION = "8.4";

// === Platform Config ===

function getPlatformConfig() {
  const key = `${process.platform}-${process.arch}`;
  const configs = {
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
  };
  return configs[key] ?? null;
}

// === Helpers ===

async function fetchJson(url) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
  return res.json();
}

async function downloadFile(url, dest) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
  await pipeline(res.body, createWriteStream(dest));
}

function versionShort(v) {
  return v.replace(".", "");
}

// === Caddy Setup ===

async function setupCaddy(config) {
  const isWindows = config.caddyAsset.endsWith(".zip");
  const name = `caddy-${config.targetTriple}${isWindows ? ".exe" : ""}`;
  const finalPath = path.join(BINARIES_DIR, name);

  if (fs.existsSync(finalPath)) {
    console.log(`  ✓ Caddy`);
    return;
  }

  const url = `https://github.com/caddyserver/caddy/releases/download/v${CADDY_VERSION}/caddy_${CADDY_VERSION}_${config.caddyAsset}`;
  const ext = config.caddyAsset.endsWith(".tar.gz") ? "tar.gz" : "zip";
  const archivePath = path.join(BINARIES_DIR, `caddy.${ext}`);

  console.log(`  ↓ Caddy ${CADDY_VERSION}...`);

  try {
    await downloadFile(url, archivePath);

    if (ext === "tar.gz") {
      await extractTar({ file: archivePath, cwd: BINARIES_DIR });
      fs.renameSync(path.join(BINARIES_DIR, "caddy"), finalPath);
      fs.chmodSync(finalPath, 0o755);
    } else {
      new AdmZip(archivePath).extractAllTo(BINARIES_DIR, true);
      fs.renameSync(path.join(BINARIES_DIR, "caddy.exe"), finalPath);
    }

    // Cleanup
    for (const f of ["LICENSE", "README.md"]) {
      const p = path.join(BINARIES_DIR, f);
      if (fs.existsSync(p)) fs.unlinkSync(p);
    }

    console.log(`  ✓ Caddy`);
  } finally {
    if (fs.existsSync(archivePath)) fs.unlinkSync(archivePath);
  }
}

// === PHP Archive Setup (macOS/Linux) ===

async function setupPhpArchiveUnix() {
  const archiveName = `php-${BUNDLED_PHP_VERSION}.tar.gz`;
  const finalPath = path.join(RESOURCES_DIR, archiveName);

  if (fs.existsSync(finalPath)) {
    console.log(`  ✓ PHP ${BUNDLED_PHP_VERSION} archive`);
    return;
  }

  const metadata = await fetchJson("https://binaries.fadogen.app/metadata-php.json");
  const versionMeta = metadata[BUNDLED_PHP_VERSION];

  if (!versionMeta) {
    throw new Error(`PHP ${BUNDLED_PHP_VERSION} not found in metadata`);
  }

  const url = `https://binaries.fadogen.app/${versionMeta.filename}`;

  console.log(`  ↓ PHP ${BUNDLED_PHP_VERSION} archive...`);
  await downloadFile(url, finalPath);
  console.log(`  ✓ PHP ${BUNDLED_PHP_VERSION} archive`);
}

// === PHP Archive Setup (Windows) ===

async function setupPhpArchiveWindows(metadata) {
  const version = BUNDLED_PHP_VERSION;
  const short = versionShort(version);
  const archiveName = `php-${version}.zip`;
  const finalPath = path.join(RESOURCES_DIR, archiveName);

  if (fs.existsSync(finalPath)) {
    console.log(`  ✓ PHP ${version} archive`);
    return;
  }

  const fullVersion = metadata[version].latest;
  // PHP 8.4+ uses VS17, PHP 8.3 and below use VS16
  const vsVersion = parseFloat(version) >= 8.4 ? "vs17" : "vs16";
  const url = `https://windows.php.net/downloads/releases/php-${fullVersion}-nts-Win32-${vsVersion}-x64.zip`;
  const tempDir = path.join(RESOURCES_DIR, `php-${version}-temp`);
  const downloadedZip = path.join(RESOURCES_DIR, `php-${version}-download.zip`);

  console.log(`  ↓ PHP ${version} (${fullVersion})...`);

  try {
    // Download PHP from windows.php.net
    await downloadFile(url, downloadedZip);

    // Extract to temp directory
    fs.mkdirSync(tempDir, { recursive: true });
    new AdmZip(downloadedZip).extractAllTo(tempDir, true);

    // Rename binaries to match our naming convention
    const phpCgi = path.join(tempDir, "php-cgi.exe");
    const phpCli = path.join(tempDir, "php.exe");
    if (fs.existsSync(phpCgi)) {
      fs.renameSync(phpCgi, path.join(tempDir, `php${short}-cgi.exe`));
    }
    if (fs.existsSync(phpCli)) {
      fs.renameSync(phpCli, path.join(tempDir, `php${short}-cli.exe`));
    }

    // Configure php.ini
    configurePhpIni(tempDir);

    // Cleanup unnecessary files
    for (const f of ["news.txt", "README.md", "snapshot.txt", "license.txt", "php.ini-production"]) {
      const p = path.join(tempDir, f);
      if (fs.existsSync(p)) fs.unlinkSync(p);
    }

    // Create final archive with php-8.4/ prefix directory
    const zip = new AdmZip();
    const files = fs.readdirSync(tempDir, { withFileTypes: true });
    for (const file of files) {
      const fullPath = path.join(tempDir, file.name);
      if (file.isDirectory()) {
        zip.addLocalFolder(fullPath, `php-${version}/${file.name}`);
      } else {
        zip.addLocalFile(fullPath, `php-${version}`);
      }
    }
    zip.writeZip(finalPath);

    console.log(`  ✓ PHP ${version} archive`);
  } finally {
    // Cleanup temp files
    if (fs.existsSync(downloadedZip)) fs.unlinkSync(downloadedZip);
    if (fs.existsSync(tempDir)) fs.rmSync(tempDir, { recursive: true });
  }
}

function configurePhpIni(phpDir) {
  const src = path.join(phpDir, "php.ini-development");
  const dest = path.join(phpDir, "php.ini");

  if (!fs.existsSync(src)) return;

  let content = fs.readFileSync(src, "utf8");

  // Enable extension_dir (relative path)
  content = content.replace(/;extension_dir = "ext"/, 'extension_dir = "ext"');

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

  // Note: opcache is left disabled on Windows due to ASLR compatibility issues

  fs.writeFileSync(dest, content);
  fs.unlinkSync(src);
}

// === Main ===

async function main() {
  const config = getPlatformConfig();
  if (!config) {
    console.warn(`[!] Unsupported platform: ${process.platform}/${process.arch}`);
    console.warn("[!] Binary setup skipped - manual setup required\n");
    return;
  }

  fs.mkdirSync(BINARIES_DIR, { recursive: true });
  fs.mkdirSync(RESOURCES_DIR, { recursive: true });

  console.log(`\n[Fadogen] Setting up binaries (${config.targetTriple})...\n`);

  // Fetch PHP metadata
  const metadata = await fetchJson("https://binaries.fadogen.app/metadata-php.json");

  // Setup Caddy (all platforms)
  await setupCaddy(config);

  // Setup PHP archive based on platform
  if (config.phpSapi === "fpm") {
    // macOS/Linux: Download tar.gz from binaries.fadogen.app
    await setupPhpArchiveUnix();
  } else {
    // Windows: Download from windows.php.net and create zip archive
    await setupPhpArchiveWindows(metadata);
  }

  console.log("\n[Fadogen] Ready!\n");
}

main().catch((err) => {
  console.error(`[!] ${err.message}`);
  process.exit(1);
});
