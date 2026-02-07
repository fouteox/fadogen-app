import { useState } from "react";
import { createFileRoute } from "@tanstack/react-router";
// TODO: Re-enable Plus when project creation is implemented
import { FolderPlus, /* Plus, */ Folder } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/GlassIconButton";
import { ProjectRow } from "@/components/projects";
import { Button } from "@/components/ui/button";
import {
  Empty,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  EmptyDescription,
} from "@/components/ui/empty";
import { WatchedDirectoriesDialog } from "@/components/watched-directories-dialog";
import { useProjectsStore } from "@/stores/projects";

export const Route = createFileRoute("/projects/")({
  component: ProjectsPage,
});

function ProjectsPage() {
  const { t } = useTranslation();
  const [isDirectoriesDialogOpen, setIsDirectoriesDialogOpen] = useState(false);

  const projects = useProjectsStore((state) => state.projects);
  const isLoading = useProjectsStore((state) => state.isLoading);
  const error = useProjectsStore((state) => state.error);

  const hasNoProjects = projects.length === 0;

  const toolbarActions = (
    <>
      <GlassIconButton
        onClick={() => setIsDirectoriesDialogOpen(true)}
        title={t("Manage Directories")}
      >
        <Folder className="size-5" />
      </GlassIconButton>
      {/* TODO: Re-enable when project creation is implemented */}
      {/* <GlassIconButton onClick={() => {}} title={t("New Project")}>
        <Plus className="size-5" />
      </GlassIconButton> */}
    </>
  );

  if (isLoading) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Projects")} actions={toolbarActions} />
        <div className="flex flex-1 items-center justify-center">
          <div className="animate-spin size-8 border-4 border-info border-t-transparent rounded-full" />
        </div>
      </div>
    );
  }

  if (error) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Projects")} actions={toolbarActions} />
        <div className="flex flex-1 items-center justify-center">
          <p className="text-sm text-destructive">{error}</p>
        </div>
      </div>
    );
  }

  if (hasNoProjects) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Projects")} actions={toolbarActions} />
        <Empty>
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <FolderPlus />
            </EmptyMedia>
            <EmptyTitle>{t("No Projects")}</EmptyTitle>
            <EmptyDescription>
              {t("Add a directory to watch for projects")}
            </EmptyDescription>
          </EmptyHeader>
          <Button
            variant="outline"
            onClick={() => setIsDirectoriesDialogOpen(true)}
          >
            {t("Manage Directories")}
          </Button>
        </Empty>
        <WatchedDirectoriesDialog
          open={isDirectoriesDialogOpen}
          onOpenChange={setIsDirectoriesDialogOpen}
        />
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Projects")} actions={toolbarActions} />
      <div className="flex-1 overflow-y-auto px-2">
        <ProjectSection title={t("Local Projects")}>
          {projects.map((project) => (
            <ProjectRow key={project.id} variant="local" project={project} />
          ))}
        </ProjectSection>
      </div>
      <WatchedDirectoriesDialog
        open={isDirectoriesDialogOpen}
        onOpenChange={setIsDirectoriesDialogOpen}
      />
    </div>
  );
}

function ProjectSection({
  title,
  children,
}: {
  title: string;
  children: React.ReactNode;
}) {
  return (
    <section className="py-2">
      <h2 className="py-2 text-xs font-medium uppercase text-muted-foreground">
        {title}
      </h2>
      <div className="flex flex-col">{children}</div>
    </section>
  );
}
