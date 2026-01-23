import { useState } from "react";
import { Link } from "@tanstack/react-router";
import {
  ChevronRight,
  Globe,
  Link as LinkIcon,
  FolderClosed,
  Loader2,
  AlertTriangle,
} from "lucide-react";
import { cn } from "@/lib/utils";
import { OnAirIndicator } from "@/components/OnAirIndicator";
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
        <span className="text-sm font-medium truncate">{props.project.name}</span>

        {/* On-air indicator (local only) */}
        {props.variant === "local" && props.project.isSharing && (
          <OnAirIndicator />
        )}

        <span className="flex-1" />

        {/* Icon badges */}
        <div className="flex items-center gap-1.5">
          {props.variant === "local" ? (
            <LocalProjectIcons project={props.project} />
          ) : (
            <DeployedProjectIcons project={props.project} />
          )}
        </div>

        {/* Chevron */}
        <ChevronRight className="size-4 text-foreground/30" />
      </div>
    </Link>
  );
}

function LocalProjectIcons({ project }: { project: Project }) {
  return (
    <>
      {project.isDeployed && <Globe className="size-3.5 text-foreground" />}
      {project.source === "standalone" ? (
        <LinkIcon className="size-3.5 text-foreground" />
      ) : (
        <FolderClosed className="size-3.5 text-foreground" />
      )}
    </>
  );
}

function DeployedProjectIcons({ project }: { project: DeployedProject }) {
  return (
    <>
      {project.deploymentStatus === "deployed" && (
        <Globe className="size-3.5 text-foreground" />
      )}
      {project.deploymentStatus === "deploying" && (
        <Loader2 className="size-3.5 animate-spin text-foreground" />
      )}
      {project.deploymentStatus === "failed" && (
        <AlertTriangle className="size-3.5 text-warning" />
      )}
    </>
  );
}
