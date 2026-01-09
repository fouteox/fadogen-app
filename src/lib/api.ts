import { invoke } from "@tauri-apps/api/core";
import type {
  Project,
  PhpVersion,
  WatchedDirectory,
  CaddyStatus,
} from "@/types";

// PHP
export const listPhpVersions = () => invoke<PhpVersion[]>("list_php_versions");
export const getDefaultPhpVersion = () =>
  invoke<string>("get_default_php_version");
export const setDefaultPhpVersion = (version: string) =>
  invoke("set_default_php_version", { version });
export const startPhpFpm = (version: string) =>
  invoke("start_php_fpm", { version });
export const stopPhpFpm = (version: string) =>
  invoke("stop_php_fpm", { version });
export const stopAllPhpFpm = () => invoke("stop_all_php_fpm");

// PHP Download
export const downloadPhpVersion = (version: string) =>
  invoke("download_php_version", { version });
export const removePhpVersion = (version: string) =>
  invoke("remove_php_version", { version });
export const getAvailablePhpVersions = () =>
  invoke<string[]>("get_available_php_versions");

// Caddy
export const startCaddy = () => invoke("start_caddy");
export const stopCaddy = () => invoke("stop_caddy");
export const getCaddyStatus = () => invoke<CaddyStatus>("get_caddy_status");

// Projects
export const listProjects = () => invoke<Project[]>("list_projects");
export const getProject = (id: string) => invoke<Project>("get_project", { id });
export const updateProject = (id: string, phpVersion: string) =>
  invoke<Project>("update_project", { id, phpVersion });
export const deleteProject = (id: string) => invoke("delete_project", { id });

// Watched Directories
export const pickAndWatchDirectory = () =>
  invoke<WatchedDirectory>("pick_and_watch_directory");
export const listWatchedDirectories = () =>
  invoke<WatchedDirectory[]>("list_watched_directories");
export const removeWatchedDirectory = (id: string) =>
  invoke("remove_watched_directory", { id });
