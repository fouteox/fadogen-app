import { createFileRoute, notFound } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/toolbar";
import { useProject } from "@/hooks/queries/use-projects";
import { projectQueries } from "@/lib/queries/projects";
import { phpQueries } from "@/lib/queries/php";
import { isNotFoundError } from "@/types";
import { ProjectWorkspace } from "@/components/projects/project-workspace";
import { projectSearch } from "@/lib/project-workspace";

export const Route = createFileRoute("/projects/$id")({
  validateSearch: projectSearch,
  loader: async ({ context: { queryClient }, params }) => {
    try {
      await Promise.all([
        queryClient.query({ ...projectQueries.detail(params.id), staleTime: "static" }),
        queryClient.query({ ...phpQueries.versions(), staleTime: "static" }),
      ]);
    } catch (err) {
      // A genuinely missing project should reach the route's not-found UI, not
      // the generic error boundary that wraps real loader failures.
      if (isNotFoundError(err)) throw notFound();
      throw err;
    }
  },
  component: ProjectDetailPage,
  notFoundComponent: ProjectNotFound,
});

function ProjectNotFound() {
  const { t } = useTranslation();
  const { id } = Route.useParams();
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Project Not Found")} showBack />
      <div className="flex flex-1 items-center justify-center px-4">
        <p className="text-sm text-muted-foreground">
          {t('The project with ID "{{id}}" was not found.', { id })}
        </p>
      </div>
    </div>
  );
}

function ProjectDetailPage() {
  const { id } = Route.useParams();
  const { space, site } = Route.useSearch();
  const navigate = Route.useNavigate();
  const { data: project } = useProject(id);
  if (!project) return null;
  return (
    <ProjectWorkspace
      key={id}
      project={project}
      space={space}
      siteId={site}
      onChange={(next) => void navigate({ replace: true, search: { space: next, site } })}
    />
  );
}
