import { useTranslation } from "react-i18next";
import type { ProcessView } from "@/bindings";
import { Link } from "@tanstack/react-router";
import { ChevronRight } from "lucide-react";
import type { Project } from "@/types";

interface ProjectRowProps {
  project: Project;
  activity: ProcessView["status"] | undefined;
}

export function ProjectRow({ project, activity }: ProjectRowProps) {
  const { t } = useTranslation();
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
        {(activity?.state === "running" || activity?.state === "starting") && (
          <span className="shrink-0 text-xs text-muted-foreground">
            {activity.state === "running" ? t("Running") : t("Starting")}
          </span>
        )}
        <ChevronRight className="size-4 shrink-0 text-muted-foreground" />
      </div>
    </Link>
  );
}
