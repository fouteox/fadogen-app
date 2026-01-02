#!/usr/bin/env node
/**
 * Downloads PHP and Caddy binaries for development.
 * Runs automatically via beforeDevCommand.
 *
 * TODO: Only macOS ARM64 supported. Add other platforms when binaries are available.
 */

import fs from "fs";
import path from "path";
import { pipeline } from "stream/promises";
import { createWriteStream } from "fs";
import { x as extractTar } from "tar";

const BINARIES_DIR = "src-tauri/binaries";
const TARGET_TRIPLE = "aarch64-apple-darwin";

const PHP_VERSIONS = ["8.3", "8.4", "8.5"];
const CADDY_VERSION = "2.10.2";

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

function versionShort(version) {
  return version.replace(".", ""); // "8.4" -> "84"
}

async function setupPhp(version, metadata) {
  const short = versionShort(version);
  const fpmName = `php${short}-fpm-${TARGET_TRIPLE}`;
  const cliName = `php${short}-cli-${TARGET_TRIPLE}`;
  const extDir = `extensions-${short}`;

  // Check if already set up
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

    // Rename php-fpm
    const fpmSrc = path.join(BINARIES_DIR, "php-fpm");
    if (fs.existsSync(fpmSrc)) {
      fs.renameSync(fpmSrc, path.join(BINARIES_DIR, fpmName));
      fs.chmodSync(path.join(BINARIES_DIR, fpmName), 0o755);
    }

    // Rename php-cli
    const cliSrc = path.join(BINARIES_DIR, "php-cli");
    if (fs.existsSync(cliSrc)) {
      fs.renameSync(cliSrc, path.join(BINARIES_DIR, cliName));
      fs.chmodSync(path.join(BINARIES_DIR, cliName), 0o755);
    }

    // Rename extensions directory
    const extSrc = path.join(BINARIES_DIR, "extensions");
    const extDest = path.join(BINARIES_DIR, extDir);
    if (fs.existsSync(extSrc)) {
      if (fs.existsSync(extDest)) fs.rmSync(extDest, { recursive: true });
      fs.renameSync(extSrc, extDest);
    }

    // Clean up LICENSE and README
    for (const file of ["LICENSE", "README.md"]) {
      const filePath = path.join(BINARIES_DIR, file);
      if (fs.existsSync(filePath)) fs.unlinkSync(filePath);
    }

    console.log(`  ✓ PHP ${version}`);
  } finally {
    if (fs.existsSync(archivePath)) fs.unlinkSync(archivePath);
  }
}

async function setupCaddy() {
  const name = `caddy-${TARGET_TRIPLE}`;
  const finalPath = path.join(BINARIES_DIR, name);

  if (fs.existsSync(finalPath)) {
    console.log(`  ✓ Caddy`);
    return;
  }

  const url = `https://github.com/caddyserver/caddy/releases/download/v${CADDY_VERSION}/caddy_${CADDY_VERSION}_mac_arm64.tar.gz`;
  const archivePath = path.join(BINARIES_DIR, "caddy.tar.gz");

  console.log(`  ↓ Caddy ${CADDY_VERSION}...`);

  try {
    await downloadFile(url, archivePath);
    await extractTar({ file: archivePath, cwd: BINARIES_DIR });

    fs.renameSync(path.join(BINARIES_DIR, "caddy"), finalPath);
    fs.chmodSync(finalPath, 0o755);

    // Clean up Caddy's LICENSE and README
    for (const file of ["LICENSE", "README.md"]) {
      const filePath = path.join(BINARIES_DIR, file);
      if (fs.existsSync(filePath)) fs.unlinkSync(filePath);
    }

    console.log(`  ✓ Caddy`);
  } finally {
    if (fs.existsSync(archivePath)) fs.unlinkSync(archivePath);
  }
}

async function main() {
  if (process.platform !== "darwin" || process.arch !== "arm64") {
    console.warn("[!] Only macOS ARM64 binaries available\n");
  }

  fs.mkdirSync(BINARIES_DIR, { recursive: true });

  console.log("\n[Fadogen] Setting up binaries...\n");

  const metadata = await fetchJson(
    "https://binaries.fadogen.app/metadata-php.json"
  );

  for (const version of PHP_VERSIONS) {
    await setupPhp(version, metadata);
  }

  await setupCaddy();

  console.log("\n[Fadogen] Ready!\n");
}

main().catch((err) => {
  console.error(`[!] ${err.message}`);
  process.exit(1);
});
