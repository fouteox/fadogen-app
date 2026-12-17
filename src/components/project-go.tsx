import { useTranslation } from "react-i18next";
import { ProjectToolchain } from "@/components/project-toolchain";
import { usePrepareProjectGo } from "@/hooks/queries/use-projects";

export function ProjectGo({ id }: { id: string }) {
  const { t } = useTranslation();
  const setup = usePrepareProjectGo(id);
  return (
    <ProjectToolchain
      title={t("Go toolchain")}
      action={t("Set up Go")}
      pending={t("Setting up Go…")}
      start={() => setup.mutate()}
      setup={setup}
    >
      {setup.isSuccess && t("Ready")}
    </ProjectToolchain>
  );
}
