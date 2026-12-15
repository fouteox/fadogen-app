import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { usePrepareProjectRust } from "@/hooks/queries/use-projects";
import { getErrorMessage } from "@/lib/utils";

export function ProjectRust({ id }: { id: string }) {
  const { t } = useTranslation();
  const setup = usePrepareProjectRust(id);
  const result = setup.data;
  return (
    <div className="space-y-2 py-3.5">
      <div className="flex items-center justify-between gap-2">
        <p className="text-sm">{t("Rust toolchain")}</p>
        <Button
          size="sm"
          variant="outline"
          disabled={setup.isPending}
          onClick={() => setup.mutate("prepare")}
        >
          {setup.isPending ? t("Setting up Rust…") : result ? t("Check again") : t("Set up Rust")}
        </Button>
      </div>
      <div role="status" className="space-y-2 text-sm text-muted-foreground">
        {setup.isError && getErrorMessage(setup.error, t("An error occurred. Please try again."))}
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
      </div>
    </div>
  );
}
