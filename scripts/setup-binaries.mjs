#!/usr/bin/env node
/**
 * Downloads PHP and Caddy binaries for development.
 * Runs automatically via beforeDevCommand.
 *
 * Supported platforms:
 * - macOS ARM64: PHP from binaries.fadogen.app (static builds)
 * - Windows x64: PHP from windows.php.net (official builds)
 */

import fs from "fs";
import path from "path";
import { pipeline } from "stream/promises";
import { createWriteStream } from "fs";
import { x as extractTar } from "tar";
import AdmZip from "adm-zip";

const BINARIES_DIR = "src-tauri/binaries";
const CADDY_VERSION = "2.10.2";

// === Platform Config ===

function getPlatformConfig() {
  const key = `${process.platform}-${process.arch}`;
  const configs = {
    "darwin-arm64": {
      targetTriple: "aarch64-apple-darwin",
      phpSapi: "fpm",
      caddyAsset: "mac_arm64.tar.gz",
    },
    "win32-x64": {
      targetTriple: "x86_64-pc-windows-msvc",
      phpSapi: "cgi",
      caddyAsset: "windows_amd64.zip",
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

// === PHP Setup (Unix - macOS/Linux) ===

async function setupPhpUnix(version, metadata, config) {
  const short = versionShort(version);
  const fpmName = `php${short}-fpm-${config.targetTriple}`;
  const cliName = `php${short}-cli-${config.targetTriple}`;
  const extDir = `extensions-${short}`;

  if (
    fs.existsSync(path.join(BINARIES_DIR, fpmName)) &&
    fs.existsSync(path.join(BINARIES_DIR, cliName)) &&
    fs.existsSync(path.join(BINARIES_DIR, extDir))
  ) {
    console.log(`  ✓ PHP ${version}`);
    return;
  }

  const url = `https://binaries.fadogen.app/${metadata[version].filename}`;
  const archivePath = path.join(BINARIES_DIR, `php-${version}.tar.gz`);

  console.log(`  ↓ PHP ${version}...`);

  try {
    await downloadFile(url, archivePath);
    await extractTar({ file: archivePath, cwd: BINARIES_DIR });

    // Rename binaries
    const renames = [
      ["php-fpm", fpmName],
      ["php-cli", cliName],
      ["extensions", extDir],
    ];
    for (const [src, dest] of renames) {
      const srcPath = path.join(BINARIES_DIR, src);
      const destPath = path.join(BINARIES_DIR, dest);
      if (fs.existsSync(srcPath)) {
        if (fs.existsSync(destPath)) fs.rmSync(destPath, { recursive: true });
        fs.renameSync(srcPath, destPath);
        if (!dest.startsWith("extensions")) fs.chmodSync(destPath, 0o755);
      }
    }

    // Cleanup
    for (const f of ["LICENSE", "README.md"]) {
      const p = path.join(BINARIES_DIR, f);
      if (fs.existsSync(p)) fs.unlinkSync(p);
    }

    console.log(`  ✓ PHP ${version}`);
  } finally {
    if (fs.existsSync(archivePath)) fs.unlinkSync(archivePath);
  }
}

// === PHP Setup (Windows) ===

async function setupPhpWindows(version, metadata, config) {
  const short = versionShort(version);
  const phpDir = path.join(BINARIES_DIR, `php${short}`);
  const cgiName = `php${short}-cgi-${config.targetTriple}.exe`;

  if (fs.existsSync(path.join(phpDir, cgiName))) {
    console.log(`  ✓ PHP ${version}`);
    return;
  }

  const fullVersion = metadata[version].latest;
  // PHP 8.4+ uses VS17, PHP 8.3 and below use VS16
  const vsVersion = parseFloat(version) >= 8.4 ? "vs17" : "vs16";
  const url = `https://windows.php.net/downloads/releases/php-${fullVersion}-nts-Win32-${vsVersion}-x64.zip`;
  const archivePath = path.join(BINARIES_DIR, `php-${version}.zip`);

  console.log(`  ↓ PHP ${version} (${fullVersion})...`);

  try {
    await downloadFile(url, archivePath);
    fs.mkdirSync(phpDir, { recursive: true });
    new AdmZip(archivePath).extractAllTo(phpDir, true);

    // Rename php-cgi.exe to include target triple
    fs.renameSync(
      path.join(phpDir, "php-cgi.exe"),
      path.join(phpDir, cgiName)
    );

    // Configure php.ini
    configurePhpIni(phpDir);

    // Cleanup unnecessary files
    for (const f of ["news.txt", "README.md", "snapshot.txt", "license.txt"]) {
      const p = path.join(phpDir, f);
      if (fs.existsSync(p)) fs.unlinkSync(p);
    }

    console.log(`  ✓ PHP ${version}`);
  } finally {
    if (fs.existsSync(archivePath)) fs.unlinkSync(archivePath);
  }
}

function configurePhpIni(phpDir) {
  const src = path.join(phpDir, "php.ini-development");
  const dest = path.join(phpDir, "php.ini");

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
  // It can be enabled later with proper file_cache configuration if needed

  fs.writeFileSync(dest, content);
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

// === Main ===

async function main() {
  const config = getPlatformConfig();
  if (!config) {
    console.warn(
      `[!] Unsupported platform: ${process.platform}/${process.arch}`
    );
    console.warn("[!] Binary setup skipped - manual setup required\n");
    return;
  }

  fs.mkdirSync(BINARIES_DIR, { recursive: true });
  console.log(`\n[Fadogen] Setting up binaries (${config.targetTriple})...\n`);

  const metadata = await fetchJson(
    "https://binaries.fadogen.app/metadata-php.json"
  );
  const versions = Object.keys(metadata).filter((v) => !metadata[v].isEol);

  for (const version of versions) {
    if (config.phpSapi === "fpm") {
      await setupPhpUnix(version, metadata, config);
    } else {
      await setupPhpWindows(version, metadata, config);
    }
  }

  await setupCaddy(config);

  console.log("\n[Fadogen] Ready!\n");
}

main().catch((err) => {
  console.error(`[!] ${err.message}`);
  process.exit(1);
});
