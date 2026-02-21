import { Link } from "@tanstack/react-router";
import { ChevronRight } from "lucide-react";
import type { Project, DeployedProject } from "@/types/project";

type ProjectRowProps =
  | {
      variant: "local";
      project: Project;
    }
  | {
      variant: "deployed";
      project: DeployedProject;
    };

export function ProjectRow(props: ProjectRowProps) {
  return (
    <Link
      to="/projects/$id"
      params={{ id: props.project.id }}
      className="group relative w-full text-left block"
    >
      {/* Hover background */}
      <div className="absolute inset-x-2 inset-y-0.5 rounded-md transition-colors duration-150 bg-transparent group-hover:bg-foreground/5" />

      {/* Content */}
      <div className="relative flex items-center gap-3 px-4 py-2">
        {/* Project name */}
        <span className="text-sm font-medium truncate">{props.project.name}</span>

        <span className="flex-1" />

        {/* Chevron */}
        <ChevronRight className="size-4 text-foreground/30" />
      </div>
    </Link>
  );
}
