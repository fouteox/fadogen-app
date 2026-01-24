// === Platform Configuration ===

export interface PlatformConfig {
  targetTriple: string;
  phpSapi: "fpm" | "cgi";
  caddyAsset: string;
}

// === PHP Metadata (API externe) ===

export interface PhpVersionMeta {
  filename?: string; // Unix : "php-8.4-darwin-arm64.tar.gz"
  latest?: string; // Windows : "8.4.1"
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

// === Type Guards ===

export function assertDefined<T>(
  value: T | undefined | null,
  message: string
): asserts value is T {
  if (value === undefined || value === null) {
    throw new Error(message);
  }
}
