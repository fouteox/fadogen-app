import { useTranslation } from "react-i18next";
import { ChevronDown, Folder, TriangleAlert } from "lucide-react";
import { Popover } from "@base-ui/react/popover";
import { Link } from "@tanstack/react-router";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { toast } from "sonner";
import type { Project } from "@/bindings";
import { ProjectServerRow } from "@/components/project-server-row";
import { ProjectModeSection } from "@/components/project-mode-section";
import { ProjectOctaneSection } from "@/components/project-octane-section";
import { ProjectProxyNotice } from "@/components/project-proxy-notice";
import { Tooltip, TooltipTrigger, TooltipContent } from "@/components/ui/tooltip";
import { OpenInIdeButton } from "@/components/open-in-ide-button";
import { Button } from "@/components/ui/button";
import { WorkspaceDialogTrigger } from "./workspace-controls";
import { Dialog, DialogTitle, DialogContent } from "@/components/ui/dialog";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { GoIcon, RustIcon } from "@/components/icons";
import { useTextOverflow } from "@/hooks/use-text-overflow";
import { usePhpVersions } from "@/hooks/queries/use-php";
import { useUpdateProject, useProjectProxyNotice } from "@/hooks/queries/use-projects";
import { projectOptions } from "@/lib/project-sharing";
import { getErrorMessage } from "@/lib/utils";

function ProxyHint({ id }: { id: string }) {
  const { t } = useTranslation();
  const notice = useProjectProxyNotice(id);
  if (!notice.data && !notice.error) return null;
  return (
    <Popover.Root>
      <Popover.Trigger
        render={
          <Button variant="outline" size="sm" className="text-[13px] text-warning">
            <TriangleAlert />
            {t("HTTP links")}
            <ChevronDown />
          </Button>
        }
      />
      <Popover.Portal>
        <Popover.Positioner sideOffset={6} className="z-50">
          <Popover.Popup
            aria-label={t("HTTP links")}
            className="w-96 rounded-md bg-popover shadow-lg"
          >
            <ProjectProxyNotice id={id} />
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

function PhpChoice({ project }: { project: Project }) {
  const { t } = useTranslation();
  const { data: versions = [], error, refetch, isFetching } = usePhpVersions();
  const update = useUpdateProject();
  if (error) {
    return (
      <div role="alert" className="flex min-w-0 items-center gap-1">
        <span
          className="truncate text-destructive"
          title={getErrorMessage(error, t("Operation failed"))}
        >
          PHP · {t("Status unavailable")}
        </span>
        <Button size="sm" variant="outline" disabled={isFetching} onClick={() => void refetch()}>
          {t("Retry")}
        </Button>
      </div>
    );
  }
  const value =
    project.php_version === "default"
      ? (versions.find((v) => v.is_default)?.version ?? t("Default"))
      : project.php_version;
  return (
    <Select
      value={project.php_version}
      onValueChange={(version) => {
        if (!version || version === project.php_version) return;
        update.mutate(
          { id: project.id, phpVersion: version },
          {
            onSuccess: () => toast.success(t("PHP version updated")),
            onError: (error) =>
              toast.error(getErrorMessage(error, t("Failed to update PHP version"))),
          },
        );
      }}
    >
      <SelectTrigger aria-label="PHP" size="sm" className="text-[13px]" disabled={update.isPending}>
        <SelectValue>PHP {value}</SelectValue>
      </SelectTrigger>
      <SelectContent>
        <SelectItem value="default">{t("Default")}</SelectItem>
        {versions
          .filter((v) => v.is_installed)
          .map((v) => (
            <SelectItem key={v.version} value={v.version}>
              {v.version}
            </SelectItem>
          ))}
      </SelectContent>
    </Select>
  );
}

export function ProjectOptions({ project }: { project: Project }) {
  const { t } = useTranslation();
  const { rust, native, php, compiled } = projectOptions(project);
  const { ref: path, clipped } = useTextOverflow<HTMLSpanElement>(project.path);
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-1.5 text-[13px]">
      {php && <PhpChoice project={project} />}
      <Dialog>
        <WorkspaceDialogTrigger
          render={
            <Button size="sm" variant="outline" className="text-[13px]">
              {compiled ? (
                rust ? (
                  <>
                    <RustIcon className="size-4" />
                    Rust
                  </>
                ) : (
                  <>
                    <GoIcon className="size-4" />
                    Go
                  </>
                )
              ) : native ? (
                t("Native")
              ) : (
                t("Container")
              )}
              <ChevronDown className="size-3.5" />
            </Button>
          }
        />
        <DialogContent>
          <DialogTitle>{t("Project settings")}</DialogTitle>
          {native && <ProjectServerRow project={project} />}
          {compiled ? (
            <Link
              className="w-fit rounded-md text-sm text-info hover:underline"
              to={rust ? "/rust" : "/go"}
            >
              {rust ? t("Rust toolchain") : t("Go toolchain")}
            </Link>
          ) : (
            <ProjectModeSection project={project} />
          )}
        </DialogContent>
      </Dialog>
      {php && (
        <Dialog>
          <WorkspaceDialogTrigger
            render={
              <Button variant="outline" size="sm" className="text-[13px]">
                {project.octane ? t("Octane") : t("No Octane")}
                <ChevronDown className="size-3.5" />
              </Button>
            }
          />
          <DialogContent>
            <DialogTitle>{t("Laravel Octane")}</DialogTitle>
            <ProjectOctaneSection project={project} />
          </DialogContent>
        </Dialog>
      )}
      {compiled && <ProxyHint id={project.id} />}
      <div className="flex min-w-0 flex-[1_1_21rem] flex-wrap items-center gap-1.5">
        <div className="min-w-0 flex-[1_1_8rem]">
          <Tooltip disabled={!clipped}>
            <TooltipTrigger
              render={
                <button
                  aria-label={t("Show folder")}
                  aria-description={project.path}
                  className="flex h-8 max-w-full items-center gap-1.5 rounded-md px-1 text-muted-foreground hover:bg-muted hover:text-foreground"
                  onClick={() =>
                    void revealItemInDir(project.path).catch((error) =>
                      toast.error(getErrorMessage(error, t("Failed to open folder"))),
                    )
                  }
                >
                  <Folder className="size-4 shrink-0" />
                  <span ref={path} dir="rtl" className="truncate">
                    <bdi>{project.path}</bdi>
                  </span>
                </button>
              }
            />
            <TooltipContent side="bottom" align="start" className="wrap-anywhere">
              {project.path}
            </TooltipContent>
          </Tooltip>
        </div>
        <div className="ml-auto flex h-8 w-52 max-w-full items-center justify-end">
          <OpenInIdeButton projectPath={project.path} />
        </div>
      </div>
    </div>
  );
}
