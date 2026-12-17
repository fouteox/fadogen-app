import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { usePrepareProjectRust } from "@/hooks/queries/use-projects";
import { ProjectToolchain } from "@/components/project-toolchain";

export function ProjectRust({ id }: { id: string }) {
  const { t } = useTranslation();
  const setup = usePrepareProjectRust(id);
  const result = setup.data;
  return (
    <ProjectToolchain
      title={t("Rust toolchain")}
      action={t("Set up Rust")}
      pending={t("Setting up Rust…")}
      start={() => setup.mutate("prepare")}
      setup={setup}
    >
      {result?.status === "ready" && t("Ready")}
      {result?.status === "missingCc" &&
        t(
          "A C compiler is required. Install build-essential on Debian or Ubuntu, or gcc on Fedora.",
        )}
      {result?.status === "missingMsvc" &&
        t("Install Visual Studio Build Tools with the Desktop development with C++ workload.")}
      {result?.status === "missingXcodeTools" && (
        <>
          <p>{t("Rust needs the Xcode Command Line Tools. Check again after installation.")}</p>
          <Button size="sm" onClick={() => setup.mutate("installDeveloperTools")}>
            {t("Install Command Line Tools")}
          </Button>
        </>
      )}
      {result?.status === "selectionRequired" &&
        t(
          "Select Rust {{minimum}} or later in rust-toolchain.toml or change the active rustup override or default, then check again.",
          { minimum: result.minimum },
        )}
      {result?.status === "updateAvailable" && (
        <>
          <p>
            {t("This project requires Rust {{minimum}} or later.", { minimum: result.minimum })}
          </p>
          <Button size="sm" onClick={() => setup.mutate("update")}>
            {t("Update Rust")}
          </Button>
        </>
      )}
    </ProjectToolchain>
  );
}
