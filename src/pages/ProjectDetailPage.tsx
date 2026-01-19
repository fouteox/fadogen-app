import type { Project } from "@/types/project";

interface ProjectDetailPageProps {
  project: Project;
}

export function ProjectDetailPage({ project }: ProjectDetailPageProps) {
  return (
    <div className="flex-1 p-4">
      <div className="flex flex-col gap-4">
        <div className="flex flex-col gap-1">
          <span className="text-sm text-muted-foreground">Path</span>
          <span className="font-mono text-sm">{project.path}</span>
        </div>
        <div className="flex flex-col gap-1">
          <span className="text-sm text-muted-foreground">Framework</span>
          <span className="capitalize">{project.framework}</span>
        </div>
        <p className="text-muted-foreground">Project details coming soon...</p>
      </div>
    </div>
  );
}
