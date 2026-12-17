import { Link } from "@tanstack/react-router";
import { ChevronRight } from "lucide-react";
import type { Project } from "@/types";

interface ProjectRowProps {
  project: Project;
}

export function ProjectRow({ project }: ProjectRowProps) {
  return (
    <Link
      to="/projects/$id"
      params={{ id: project.id }}
      className="group relative w-full text-left block"
    >
      <div className="absolute inset-x-2 inset-y-0.5 rounded-md transition-colors duration-150 bg-transparent group-hover:bg-foreground/5" />

      <div className="relative flex items-center gap-3 px-4 py-2">
        <span className="text-sm font-medium truncate">{project.name}</span>
        <span className="ml-auto max-w-1/2 truncate text-xs text-muted-foreground">
          {project.local_url}
        </span>
        <ChevronRight className="size-4 shrink-0 text-muted-foreground" />
      </div>
    </Link>
  );
}
