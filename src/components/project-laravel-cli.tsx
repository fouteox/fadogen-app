import { useTranslation } from "react-i18next";
import { ProjectToolchain } from "@/components/project-toolchain";
import { usePrepareLaravelCli } from "@/hooks/queries/use-projects";

export function ProjectLaravelCli({ id }: { id: string }) {
  const { t } = useTranslation();
  const setup = usePrepareLaravelCli(id);
  return (
    <ProjectToolchain
      title="Laravel CLI"
      action={t("Set up Laravel CLI")}
      pending={t("Checking Laravel CLI…")}
      start={() => setup.mutate()}
      setup={setup}
    >
      {setup.isSuccess && t("Ready")}
    </ProjectToolchain>
  );
}
