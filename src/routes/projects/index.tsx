import { useState } from "react";
import { createFileRoute, Link } from "@tanstack/react-router";
import { FolderPlus, Plus, Folder } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ProjectRow } from "@/components/projects/project-row";
import { Button, buttonVariants } from "@/components/ui/button";
import {
  Empty,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  EmptyDescription,
} from "@/components/ui/empty";
import { WatchedDirectoriesDialog } from "@/components/watched-directories-dialog";
import { useProjects, useProjectActivity } from "@/hooks/queries/use-projects";
import { useCurrentTeam } from "@/hooks/queries/use-teams";
import { projectLinks, serverActivity } from "@/lib/project-list";
import { cn } from "@/lib/utils";
import { projectQueries } from "@/lib/queries/projects";

export const Route = createFileRoute("/projects/")({
  loader: ({ context: { queryClient } }) =>
    queryClient.query({ ...projectQueries.list(), staleTime: "static" }),
  component: ProjectsPage,
});

function ProjectsPage() {
  const { t } = useTranslation();
  const [isDirectoriesDialogOpen, setIsDirectoriesDialogOpen] = useState(false);

  const { data: projects = [], error } = useProjects();

  const hasNoProjects = projects.length === 0;
  const team = useCurrentTeam();
  const activity = useProjectActivity(!hasNoProjects);

  const toolbarActions = (
    <>
      <GlassIconButton
        onClick={() => setIsDirectoriesDialogOpen(true)}
        title={t("Manage Directories")}
      >
        <Folder className="size-5" />
      </GlassIconButton>
      <Link
        to="/projects/new"
        title={t("New Project")}
        aria-label={t("New Project")}
        className={cn(buttonVariants(), "rounded-full px-4")}
      >
        <Plus className="size-4" />
        {t("New Project")}
      </Link>
    </>
  );

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      <Toolbar title={t("Projects")} actions={toolbarActions} />
      {error ? (
        <div className="flex flex-1 items-center justify-center">
          <p role="alert" className="text-sm text-destructive">
            {error.message}
          </p>
        </div>
      ) : hasNoProjects ? (
        <Empty>
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <FolderPlus />
            </EmptyMedia>
            <EmptyTitle>{t("No Projects")}</EmptyTitle>
            <EmptyDescription>{t("Add a directory to watch for projects")}</EmptyDescription>
          </EmptyHeader>
          <Button variant="outline" onClick={() => setIsDirectoriesDialogOpen(true)}>
            {t("Manage Directories")}
          </Button>
        </Empty>
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto">
          <ul aria-label={t("Local Projects")} className="divide-y divide-border/70">
            {projects.map((project) => (
              <ProjectRow
                key={project.id}
                project={project}
                links={projectLinks(project.id, team?.deploymentSites)}
                activity={serverActivity(project, activity.data?.[project.id])}
                activityAvailable={activity.isSuccess}
              />
            ))}
          </ul>
        </div>
      )}
      <WatchedDirectoriesDialog
        open={isDirectoriesDialogOpen}
        onOpenChange={setIsDirectoriesDialogOpen}
      />
    </div>
  );
}
