import type { Project } from "@/types";
import { useTranslation } from "react-i18next";
import { usePrepareProjectRust } from "@/hooks/queries/use-projects";
import { ProjectToolchain } from "@/components/project-toolchain";

export function ProjectRust({ project }: { project: Project }) {
  const { t } = useTranslation();
  const setup = usePrepareProjectRust(project.id);
  const result = setup.data;
  const resolution =
    result?.status === "missingXcodeTools"
      ? { label: t("Install Command Line Tools"), run: () => setup.mutate("installDeveloperTools") }
      : result?.status === "updateAvailable"
        ? { label: t("Update Rust"), run: () => setup.mutate("update") }
        : undefined;
  return (
    <ProjectToolchain
      project={project}
      ready={result?.status === "ready"}
      action={t("Prepare Rust")}
      pending={t("Preparing Rust…")}
      start={() => setup.mutate("prepare")}
      setup={setup}
      resolution={resolution}
    >
      {result?.status === "missingCc" &&
        t(
          "A C compiler is required. Install build-essential on Debian or Ubuntu, or gcc on Fedora.",
        )}
      {result?.status === "missingMsvc" &&
        t("Install Visual Studio Build Tools with the Desktop development with C++ workload.")}
      {result?.status === "missingXcodeTools" && (
        <p>
          {t(
            "Rust needs the Xcode Command Line Tools. Resume setup after macOS finishes installing them.",
          )}
        </p>
      )}
      {result?.status === "selectionRequired" &&
        t(
          "Select Rust {{minimum}} or later in rust-toolchain.toml or change the active rustup override or default, then check again.",
          { minimum: result.minimum },
        )}
      {result?.status === "updateAvailable" && (
        <p>{t("This project requires Rust {{minimum}} or later.", { minimum: result.minimum })}</p>
      )}
    </ProjectToolchain>
  );
}
