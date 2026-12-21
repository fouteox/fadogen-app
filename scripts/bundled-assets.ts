import type { Checksum, GitHubAsset, PlatformConfig } from "./types/index.js";

export const CADDY_REPO = "caddyserver/caddy";
export const MAILPIT_REPO = "axllent/mailpit";
export const CLOUDFLARED_REPO = "cloudflare/cloudflared";

export const PLATFORM_CONFIGS: Record<string, PlatformConfig> = {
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

/** Extracts the sha256 checksum from a GitHub release asset digest. */
export function checksumFromDigest(asset: GitHubAsset, label: string): Checksum {
  const hex = asset.digest?.match(/^sha256:([0-9a-f]{64})$/)?.[1];
  if (!hex) {
    throw new Error(`${label}: no sha256 digest published for ${asset.name}`);
  }
  return { algorithm: "sha256", hex };
}

export function caddyChecksum(text: string, assetFileName: string): Checksum {
  for (const line of text.split("\n")) {
    const [hex, name] = line.trim().split(/\s+/);
    if (name === assetFileName && hex && /^[0-9a-f]{128}$/.test(hex)) {
      return { algorithm: "sha512", hex };
    }
  }
  throw new Error(`Caddy: checksum not found for ${assetFileName}`);
}
