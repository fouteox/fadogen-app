import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";
import { useProjectsStore } from "@/stores/projects";

export const Route = createFileRoute("/projects/$id")({
  component: ProjectDetailPage,
});

function ProjectDetailPage() {
  const { t } = useTranslation();
  const { id } = Route.useParams();
  const projects = useProjectsStore((state) => state.projects);
  const project = projects.find((p) => p.id === id);

  if (!project) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Project Not Found")} showBack />
        <div className="flex-1 px-2">
          <p className="text-muted-foreground">
            {t("The project with ID \"{{id}}\" was not found.", { id })}
          </p>
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={project.name} showBack />
      <div className="flex-1 px-2">
        <div className="flex flex-col gap-4">
          <div className="flex flex-col gap-1">
            <span className="text-sm text-muted-foreground">{t("Path")}</span>
            <span className="font-mono text-sm">{project.path || t("N/A")}</span>
          </div>
          <div className="flex flex-col gap-1">
            <span className="text-sm text-muted-foreground">{t("Local URL")}</span>
            <a
              href={project.local_url}
              target="_blank"
              rel="noopener noreferrer"
              className="font-mono text-sm text-primary hover:underline"
            >
              {project.local_url}
            </a>
          </div>
          <div className="flex flex-col gap-1">
            <span className="text-sm text-muted-foreground">{t("PHP Version")}</span>
            <span>{project.php_version || t("N/A")}</span>
          </div>
          <p className="text-muted-foreground">
            {t("Project details coming soon...")}
          </p>
        </div>
      </div>
    </div>
  );
}
