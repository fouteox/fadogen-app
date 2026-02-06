// === Platform Configuration ===

export interface PlatformConfig {
  targetTriple: string;
  phpSapi: "fpm" | "cgi";
  caddyAsset: string;
  mailpitAsset: string;
  cloudflaredAsset: string;
  nodeArch: "x64" | "arm64";
  nodePlatform: "darwin" | "linux" | "win";
}

// === PHP Metadata (API externe) ===

export interface PhpVersionMeta {
  filename: string;    // e.g., "php-8.4.17-darwin-arm64.tar.gz"
  latest: string;      // e.g., "8.4.17"
  releaseDate: string; // e.g., "15 Jan 2026"
  sha256: string;
  isEol: boolean;
}

export interface PhpMetadata {
  [version: string]: PhpVersionMeta | undefined;
}

// === Composer Metadata (API externe) ===

export interface ComposerMetadata {
  latest: string;   // e.g., "2.8.12"
  filename: string; // e.g., "composer-2.8.12.tar.gz"
  sha256: string;
}

// === Node.js Metadata (endoflife.date API) ===

export interface EndOfLifeVersion {
  name: string;       // Cycle name, e.g., "22"
  codename: string;
  latest: {
    name: string;     // e.g., "22.21.0"
  };
  isLts: boolean;
  isEol: boolean;
}

export interface EndOfLifeAPIResponse {
  result: {
    releases: EndOfLifeVersion[];
  };
}

// === GitHub Release Types ===

export interface GitHubAsset {
  name: string;
  browser_download_url: string;
}

export interface GitHubRelease {
  tag_name: string;
  assets: GitHubAsset[];
}

// === Type Guards ===

export function assertDefined<T>(
  value: T | undefined | null,
  message: string
): asserts value is T {
  if (value === undefined || value === null) {
    throw new Error(message);
  }
}
