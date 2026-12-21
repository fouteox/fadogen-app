import type { CompilerLanguage } from "@/bindings";
import { hasProjectProcesses } from "@/lib/project-server";
import type { Project } from "@/types";

export type Language = CompilerLanguage;

export function toolchainProjects(projects: Project[], language: Language) {
  return projects
    .filter((project) => hasProjectProcesses(project) && project.server === `laravel-${language}`)
    .sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
}

export const setupKey = (language: Language) => ["toolchain", language] as const;
