// === Platform Configuration ===

export interface PlatformConfig {
  targetTriple: string;
  phpSapi: "fpm" | "cgi";
  caddyAsset: string;
  mailpitAsset: string;
  cloudflaredAsset: string;
}

// === PHP Metadata (external API) ===

export interface PhpVersionMeta {
  filename: string; // e.g., "php-8.4.17-darwin-arm64.tar.gz"
  latest: string; // e.g., "8.4.17"
  releaseDate: string; // e.g., "15 Jan 2026"
  sha256: string;
  isEol: boolean;
}

export interface PhpMetadata {
  [version: string]: PhpVersionMeta | undefined;
}

// === Composer Metadata (external API) ===

export interface ComposerMetadata {
  latest: string; // e.g., "2.11.3"
  filename: string; // e.g., "composer-2.11.3-<sha256>-any-any.tar.gz"
  sha256: string;
}

// === GitHub Release Types ===

export interface GitHubAsset {
  name: string;
  browser_download_url: string;
  digest: string | null; // e.g., "sha256:<hex>", null on old assets
}

export interface GitHubRelease {
  tag_name: string;
  assets: GitHubAsset[];
}

// === Integrity ===

export interface Checksum {
  algorithm: "sha256" | "sha512";
  hex: string;
}

// === Type Guards ===

export function assertDefined<T>(value: T | undefined | null, message: string): asserts value is T {
  if (value === undefined || value === null) {
    throw new Error(message);
  }
}
