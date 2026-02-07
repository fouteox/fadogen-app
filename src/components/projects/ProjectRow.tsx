import { useState } from "react";
import { Link } from "@tanstack/react-router";
import {
  ChevronRight,
  // Globe,
  // Link as LinkIcon,
  // FolderClosed,
  // Loader2,
  // AlertTriangle,
} from "lucide-react";
import { cn } from "@/lib/utils";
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
  const [isHovered, setIsHovered] = useState(false);

  return (
    <Link
      to="/projects/$id"
      params={{ id: props.project.id }}
      onMouseEnter={() => setIsHovered(true)}
      onMouseLeave={() => setIsHovered(false)}
      className="relative w-full text-left block"
    >
      {/* Hover background */}
      <div
        className={cn(
          "absolute inset-x-2 inset-y-0.5 rounded-md transition-colors duration-150",
          isHovered ? "bg-foreground/5" : "bg-transparent"
        )}
      />

      {/* Content */}
      <div className="relative flex items-center gap-3 px-4 py-2">
        {/* Project name */}
        <span className="text-sm font-medium truncate">
          {props.project.name}
        </span>

        <span className="flex-1" />

        {/* TODO: Re-enable when differentiating local vs deployed projects */}
        {/* <div className="flex items-center gap-1.5">
          {props.variant === "local" ? (
            <LocalProjectIcons project={props.project} />
          ) : (
            <DeployedProjectIcons project={props.project} />
          )}
        </div> */}

        {/* Chevron */}
        <ChevronRight className="size-4 text-foreground/30" />
      </div>
    </Link>
  );
}

// function LocalProjectIcons({ project }: { project: Project }) {
//   const isWatched = project.watched_directory_id !== null;
//
//   if (isWatched) {
//     return <FolderClosed className="size-3.5 text-foreground" />;
//   }
//   return <LinkIcon className="size-3.5 text-foreground" />;
// }
//
// function DeployedProjectIcons({ project }: { project: DeployedProject }) {
//   switch (project.deploymentStatus) {
//     case "deployed":
//       return <Globe className="size-3.5 text-foreground" />;
//     case "deploying":
//       return <Loader2 className="size-3.5 animate-spin text-foreground" />;
//     case "failed":
//       return <AlertTriangle className="size-3.5 text-warning" />;
//     default:
//       return null;
//   }
// }
