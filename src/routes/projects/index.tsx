import { useState } from "react";
import { createFileRoute, Link } from "@tanstack/react-router";
import { ChevronRight, FolderPlus, Plus, Folder } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ProjectRow } from "@/components/projects/project-row";
import { Switch } from "@/components/ui/switch";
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
import {
  isUnrecognizedFolder,
  projectLinks,
  projectListSearch,
  serverActivity,
  visibleProjects,
} from "@/lib/project-list";
import { useProjectReturn } from "@/components/projects/use-project-return";
import { cn, getErrorMessage } from "@/lib/utils";
import { projectQueries } from "@/lib/queries/projects";

export const Route = createFileRoute("/projects/")({
  validateSearch: projectListSearch,
  loader: ({ context: { queryClient } }) =>
    queryClient.query({ ...projectQueries.list(), staleTime: "static" }),
  component: ProjectsPage,
});

function ProjectsPage() {
  const { t } = useTranslation();
  const [isDirectoriesDialogOpen, setIsDirectoriesDialogOpen] = useState(false);

  const { folders = false } = Route.useSearch();
  const navigate = Route.useNavigate();
  const { data: entries = [], error, refetch, isFetching } = useProjects();
  const team = useCurrentTeam();
  const { projects, folderCount } = visibleProjects(entries, folders, team?.deploymentSites);

  const hasNoProjects = projects.length === 0;
  const restore = useProjectReturn(!error && !isFetching && !hasNoProjects);
  const activity = useProjectActivity(entries.length > folderCount);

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
        className={cn(
          buttonVariants(),
          "rounded-full px-4 @max-[22rem]/projects:size-9 @max-[22rem]/projects:px-0",
        )}
      >
        <Plus className="size-4" />
        <span className="@max-[22rem]/projects:sr-only">{t("New Project")}</span>
      </Link>
    </>
  );

  return (
    <div className="@container/projects flex min-h-0 min-w-0 flex-1 flex-col">
      <Toolbar title={t("Projects")} actions={toolbarActions} />
      {(folderCount > 0 || folders) && (
        <label className="flex items-center gap-2 border-b border-border/70 px-4 py-2 text-sm text-muted-foreground">
          <Switch
            checked={folders}
            aria-label={t("Show unrecognized folders")}
            onCheckedChange={(checked) =>
              void navigate({ replace: true, search: checked ? { folders: true } : {} })
            }
          />
          {t("Show unrecognized folders")}
          <span aria-hidden="true" className="rounded-full bg-muted px-2 text-xs tabular-nums">
            {folderCount}
          </span>
        </label>
      )}
      {error ? (
        <>
          <div className="flex items-center justify-between gap-3 p-4">
            <div role="alert" className="text-sm">
              <p className="wrap-anywhere text-destructive">
                {getErrorMessage(error, t("Operation failed"))}
              </p>
              {!hasNoProjects && (
                <p>{t("Showing the last known projects. Refresh to use them.")}</p>
              )}
            </div>
            <Button
              size="sm"
              variant="outline"
              disabled={isFetching}
              onClick={() => void refetch()}
            >
              {t("Retry")}
            </Button>
          </div>
          {!hasNoProjects && (
            <ul
              aria-label={t("Local Projects")}
              className="min-h-0 flex-1 divide-y overflow-y-auto"
            >
              {projects.map((project) => (
                <li key={project.id} className="px-4 py-2 text-sm wrap-anywhere">
                  <strong>{project.name}</strong>
                  <p className="text-muted-foreground">
                    {isUnrecognizedFolder(project, team?.deploymentSites)
                      ? project.path
                      : project.local_url}
                  </p>
                </li>
              ))}
            </ul>
          )}
        </>
      ) : hasNoProjects ? (
        <Empty>
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <FolderPlus />
            </EmptyMedia>
            <EmptyTitle>{folderCount ? t("No projects detected") : t("No Projects")}</EmptyTitle>
            <EmptyDescription>
              {folderCount
                ? t("Show unrecognized folders to inspect or configure them.")
                : t("Add a directory to watch for projects")}
            </EmptyDescription>
          </EmptyHeader>
          <Button variant="outline" onClick={() => setIsDirectoriesDialogOpen(true)}>
            {t("Manage Directories")}
          </Button>
        </Empty>
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto">
          <ul {...restore} aria-label={t("Local Projects")} className="divide-y divide-border/70">
            {projects.map((project) =>
              isUnrecognizedFolder(project, team?.deploymentSites) ? (
                <li key={project.id} data-project={project.id} className="px-4 py-2">
                  <Link
                    data-target="project"
                    to="/projects/$id"
                    params={{ id: project.id }}
                    className="group grid grid-cols-1 items-center gap-x-3 gap-y-1 rounded-md py-1 hover:bg-foreground/5 focus-visible:outline-2 focus-visible:outline-ring @min-[26rem]/projects:grid-cols-2 @min-[38rem]/projects:grid-cols-[minmax(0,1fr)_minmax(0,1.25fr)_14.25rem]"
                  >
                    <span className="flex min-w-0 items-center gap-3 px-1">
                      <Folder
                        aria-hidden="true"
                        className="h-5 w-9 shrink-0 text-muted-foreground"
                      />
                      <span className="min-w-0">
                        <span className="block truncate text-sm font-semibold group-focus-visible:whitespace-normal group-focus-visible:wrap-anywhere">
                          {project.name}
                        </span>
                        <span
                          title={project.path}
                          className="truncate-start text-xs text-muted-foreground group-focus-visible:whitespace-normal group-focus-visible:wrap-anywhere group-focus-visible:[direction:ltr]"
                        >
                          {project.path}
                        </span>
                      </span>
                    </span>
                    <span className="px-1 text-[0.8125rem] text-muted-foreground">
                      {t("Unrecognized folder")}
                    </span>
                    <span className="flex items-center gap-1 px-1 text-sm @min-[38rem]/projects:justify-self-end">
                      {t("Details")}{" "}
                      <ChevronRight aria-hidden="true" className="size-4 text-muted-foreground" />
                    </span>
                  </Link>
                </li>
              ) : (
                <ProjectRow
                  key={project.id}
                  project={project}
                  links={projectLinks(project.id, team?.deploymentSites)}
                  activeTools={activity.data?.[project.id]?.active}
                  activity={serverActivity(project, activity.data?.[project.id])}
                  activityAvailable={activity.isSuccess}
                />
              ),
            )}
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
