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
        <span className="flex-1" />
        {activity && (
          <span className="text-xs text-muted-foreground">
            {activity.state === "running" ? t("Running") : t("Starting")}
          </span>
        )}
        <ChevronRight className="size-4 text-foreground/30" />
      </div>
    </Link>
  );
}
