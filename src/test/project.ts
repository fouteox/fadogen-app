import type { ProjectBuild } from "@/bindings";
import { DEV_MODE, type DevMode, type Project } from "@/types";

export function projectFixture(mode: DevMode = DEV_MODE.NATIVE): Project {
  return {
    id: "11112222-3333-4444-5555-666677778888",
    path: "/Users/dev/Sites/app",
    name: "app",
    local_url: "https://app.dev.localhost",
    php_version: "8.4",
    watched_directory_id: null,
    mode,
    mode_notice_acknowledged: true,
    sharing_password: null,
    sharing_password_hash: null,
    container_port: mode === DEV_MODE.CONTAINER ? 49152 : null,
    octane_port: null,
    octane_admin_port: null,
    process_port: null,
    manual_port: null,
    server: "php",
    container_born_on: false,
    octane: false,
    created_at: "2026-09-18T00:00:00Z",
    updated_at: "2026-09-18T00:00:00Z",
  };
}

export const project: Project = {
  ...projectFixture(),
  id: "project",
  path: "/work/app",
  php_version: "default",
  mode_notice_acknowledged: false,
};

export function buildFixture(values: Partial<ProjectBuild> = {}): ProjectBuild {
  return {
    startedAt: Date.now(),
    activity: null,
    progress: null,
    duration: null,
    problem: null,
    errors: 0,
    watching: false,
    ...values,
  };
}
