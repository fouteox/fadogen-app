import { Link } from "@tanstack/react-router";
import { ChevronRight, RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { ErrorBanner } from "@/components/error-banner";
import { GoIcon, RustIcon } from "@/components/icons";
import { ProjectGo } from "@/components/project-go";
import { ProjectRust } from "@/components/project-rust";
import { Toolbar } from "@/components/toolbar";
import { Button, buttonVariants } from "@/components/ui/button";
import { Empty, EmptyHeader, EmptyTitle } from "@/components/ui/empty";
import { Spinner } from "@/components/ui/spinner";
import { useCompiler, useProjects } from "@/hooks/queries/use-projects";
import { toolchainProjects, type Language } from "@/lib/toolchains";
import { getErrorMessage } from "@/lib/utils";

function Compiler({ language }: { language: Language }) {
  const { t } = useTranslation();
  const compiler = useCompiler(language);
  const info = compiler.data;
  const origins = { system: t("System"), rustup: "rustup", mise: "mise", fadogen: "Fadogen" };
  return (
    <div className="flex flex-wrap items-center gap-4 px-4 py-3">
      <div className="min-w-0 flex-[1_1_12rem]">
        {compiler.isError ? (
          <ErrorBanner
            error={getErrorMessage(compiler.error, t("Could not detect the compiler."))}
          />
        ) : (
          <div role="status" aria-busy={compiler.isFetching} className="space-y-1 wrap-anywhere">
            <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
              <span className="text-muted-foreground">{t("On this computer")}</span>
              {compiler.isPending ? (
                <span>{t("Loading...")}</span>
              ) : info ? (
                <>
                  <span className="font-medium">{info.version ?? t("Unknown version")}</span>
                  <span className="text-muted-foreground">
                    <span aria-hidden="true" className="mr-3">
                      ·
                    </span>
                    {origins[info.source]}
                  </span>
                </>
              ) : (
                <span>{t("No compiler detected")}</span>
              )}
            </div>
            {info && (
              <code
                dir="ltr"
                className="block select-text text-[0.8125rem] text-muted-foreground [overflow-wrap:anywhere]"
              >
                {info.path}
              </code>
            )}
          </div>
        )}
      </div>
      <Button
        size="sm"
        variant="outline"
        disabled={compiler.isFetching}
        className="ml-auto"
        focusableWhenDisabled
        onClick={() => compiler.refetch()}
      >
        {compiler.isFetching ? <Spinner /> : <RefreshCw aria-hidden="true" />} {t("Refresh")}
      </Button>
    </div>
  );
}

export function ToolchainPage({ language }: { language: Language }) {
  const { t } = useTranslation();
  const projects = useProjects();
  const rows = toolchainProjects(projects.data ?? [], language);
  const rust = language === "rust";
  const Icon = rust ? RustIcon : GoIcon;
  const ProjectSetup = rust ? ProjectRust : ProjectGo;

  return (
    <div className="flex min-w-0 flex-1 flex-col">
      <Toolbar title={rust ? t("Rust") : t("Go")} />
      <div className="flex-1 space-y-6 overflow-y-auto p-4 text-sm">
        <section className="divide-y rounded-xl border">
          <div className="flex items-center gap-4 p-4">
            <div className="flex size-10 shrink-0 items-center justify-center rounded-lg bg-muted">
              <Icon />
            </div>
            <div className="space-y-1 wrap-anywhere">
              <h2 className="text-base font-semibold">
                {rust ? t("Rust toolchain") : t("Go toolchain")}
              </h2>
              <p className="text-muted-foreground">
                {rust
                  ? t("When you prepare or start a project, Fadogen installs rustup if needed.")
                  : t("When you prepare or start a project, Fadogen downloads Go if needed.")}
              </p>
            </div>
          </div>
          <Compiler language={language} />
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 px-4 py-3">
            <span className="text-muted-foreground">{t("Version files")}</span>
            <code className="text-[0.8125rem] wrap-anywhere">
              {rust ? "Cargo.toml · rust-toolchain.toml" : "go.mod"}
            </code>
          </div>
        </section>

        {projects.isPending ? (
          <p role="status" className="flex items-center gap-2 text-muted-foreground">
            <Spinner /> {t("Loading...")}
          </p>
        ) : projects.isError ? (
          <div className="space-y-2">
            <ErrorBanner
              error={getErrorMessage(projects.error, t("An error occurred. Please try again."))}
            />
            <Button
              size="sm"
              variant="outline"
              disabled={projects.isFetching}
              onClick={() => projects.refetch()}
            >
              {t("Retry")}
            </Button>
          </div>
        ) : rows.length === 0 ? (
          <Empty>
            <EmptyHeader>
              <EmptyTitle>{rust ? t("No Rust projects") : t("No Go projects")}</EmptyTitle>
            </EmptyHeader>
            <Link to="/projects" className={buttonVariants({ variant: "outline", size: "sm" })}>
              {t("View projects")} <ChevronRight aria-hidden="true" />
            </Link>
          </Empty>
        ) : (
          <section className="space-y-2">
            <h2 className="px-1 font-medium text-muted-foreground">
              {rust ? t("Rust projects") : t("Go projects")}
            </h2>
            <ul className="divide-y rounded-xl border">
              {rows.map((project) => (
                <ProjectSetup key={project.id} project={project} />
              ))}
            </ul>
          </section>
        )}
      </div>
    </div>
  );
}
