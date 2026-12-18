import type { Project } from "@/types";
import { useTranslation } from "react-i18next";
import { ProjectToolchain } from "@/components/project-toolchain";
import { usePrepareProjectGo } from "@/hooks/queries/use-projects";

export function ProjectGo({ project }: { project: Project }) {
  const { t } = useTranslation();
  const setup = usePrepareProjectGo(project.id);
  return (
    <ProjectToolchain
      project={project}
      ready={setup.status === "success"}
      action={t("Prepare Go")}
      pending={t("Preparing Go…")}
      start={() => setup.mutate()}
      setup={setup}
    />
  );
}
