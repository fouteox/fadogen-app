import { ProjectCard } from "@/components/project-card";
import type { Project, PhpVersion } from "@/types";

interface ProjectListProps {
  projects: Project[];
  phpVersions: PhpVersion[];
  onOpenUrl: (url: string) => void;
  onOpenFolder: (path: string) => void;
  onChangePhp: (projectId: string, version: string) => void;
}

export function ProjectList({
  projects,
  phpVersions,
  onOpenUrl,
  onOpenFolder,
  onChangePhp,
}: ProjectListProps) {
  if (projects.length === 0) {
    return (
      <div className="flex flex-col items-center justify-center py-12 text-muted-foreground">
        <p>No projects yet.</p>
        <p className="text-sm">Add a watched directory in Settings to get started.</p>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-3">
      {projects.map((project) => (
        <ProjectCard
          key={project.id}
          project={project}
          phpVersions={phpVersions}
          onOpenUrl={onOpenUrl}
          onOpenFolder={onOpenFolder}
          onChangePhp={onChangePhp}
        />
      ))}
    </div>
  );
}
