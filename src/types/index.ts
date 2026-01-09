// Miroir des structs Rust

export interface Project {
  id: string;
  path: string;
  name: string;
  local_url: string;
  php_version: string;
  watched_directory_id: string | null;
  created_at: string;
  updated_at: string;
}

export interface PhpVersion {
  version: string;
  short: string;
  is_default: boolean;
  is_installed: boolean;
  fpm_status: "stopped" | "running" | "not_installed";
}

export interface DownloadProgress {
  version: string;
  bytes_downloaded: number;
  total_bytes: number;
  percentage: number;
}

export interface WatchedDirectory {
  id: string;
  path: string;
  created_at: string;
}

export type CaddyStatus = "stopped" | "running";
