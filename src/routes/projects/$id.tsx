import { useState } from "react";
import { ProjectProduction } from "@/components/projects/project-production";
import { projectSearch } from "@/lib/project-workspace";
import { ManualProcesses } from "@/components/manual-processes";
import { createFileRoute, notFound } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/toolbar";
import { useProject, useUpdateProject, useSetSharingPassword } from "@/hooks/queries/use-projects";
import { usePhpVersions } from "@/hooks/queries/use-php";
import { projectQueries } from "@/lib/queries/projects";
import { phpQueries } from "@/lib/queries/php";
import { DEV_MODE, isNotFoundError } from "@/types";
import { useTunnelState, useStartTunnel, useStopTunnel } from "@/hooks/queries/use-tunnels";
import { revealItemInDir, openUrl } from "@tauri-apps/plugin-opener";
import {
  ChevronRight,
  ArrowUpRight,
  Copy,
  Check,
  Globe,
  Loader2,
  RefreshCw,
  Square,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { Tooltip, TooltipTrigger, TooltipContent } from "@/components/ui/tooltip";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { toast } from "sonner";
import { getErrorMessage } from "@/lib/utils";
import { useCopyToClipboard } from "@/hooks/use-copy-to-clipboard";
import { OnAirIndicator } from "@/components/on-air-indicator";
import { OpenInIdeButton } from "@/components/open-in-ide-button";
import { ProjectContainerSection } from "@/components/project-container-section";
import { ProjectOctaneSection } from "@/components/project-octane-section";
import { ShareAssets } from "@/components/share-assets";
import { ProjectServerRow } from "@/components/project-server-row";
import { ProjectProxyNotice } from "@/components/project-proxy-notice";
import { ProjectProcesses } from "@/components/project-processes";
import { hasProjectProcesses, isServedByPhp } from "@/lib/project-server";
import { ProjectModeSection } from "@/components/project-mode-section";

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
  const { t } = useTranslation();
  const { id } = Route.useParams();
  const { data: project } = useProject(id);
  const { space, site } = Route.useSearch();
  const navigate = Route.useNavigate();
  const [actions, setActions] = useState<HTMLDivElement | null>(null);
  const production = space === "production";
  const updateProjectMutation = useUpdateProject();

  const { data: phpVersions = [] } = usePhpVersions();

  const tunnelState = useTunnelState(id);
  const startTunnelMutation = useStartTunnel();
  const stopTunnelMutation = useStopTunnel();

  const { hasCopied: hasCopiedUrl, copy: copyUrl } = useCopyToClipboard();
  const { hasCopied: hasCopiedPassword, copy: copyPassword } = useCopyToClipboard();
  const sharingPasswordMutation = useSetSharingPassword();

  // The loader guarantees the project is cached before this renders (a missing
  // project is routed to `notFoundComponent`). This narrows the type for the
  // rare case where the cache entry was evicted mid-render.
  if (!project) return null;

  const toolbar = (
    <Toolbar
      title={project.name}
      showBack
      center={
        <div
          role="radiogroup"
          aria-label={t("Project view")}
          className="flex items-center rounded-full border bg-muted/40 p-0.5"
        >
          {(["development", "production"] as const).map((id) => (
            <label
              key={id}
              className="cursor-pointer rounded-full px-3 py-1 text-[13px] has-checked:bg-background has-checked:font-semibold has-focus-visible:outline-2"
            >
              <input
                type="radio"
                name="project-space"
                className="sr-only"
                checked={(space ?? "development") === id}
                onChange={() => void navigate({ replace: true, search: { space: id, site } })}
              />
              {id === "production" ? t("Production") : t("Development")}
            </label>
          ))}
        </div>
      }
      actions={<div ref={setActions} />}
    />
  );
  if (production)
    return (
      <div className="flex min-w-0 flex-1 flex-col">
        {toolbar}
        <ProjectProduction project={project} actions={actions} siteId={site} />
      </div>
    );
  const handleOpenPath = async () => {
    try {
      await revealItemInDir(project.path);
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to open folder")));
    }
  };

  const handleOpenUrl = async () => {
    try {
      await openUrl(project.local_url);
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to open URL")));
    }
  };

  const handlePhpVersionChange = async (value: string | null) => {
    if (!value) return;
    try {
      await updateProjectMutation.mutateAsync({ id: project.id, phpVersion: value });
      toast.success(t("PHP version updated"));
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to update PHP version")));
    }
  };

  const installedPhpVersions = phpVersions.filter((v) => v.is_installed);
  const defaultPhpVersion = phpVersions.find((v) => v.is_default)?.version ?? null;

  return (
    <div className="flex flex-1 flex-col">
      {toolbar}
      <div className="min-h-0 flex-1 overflow-y-auto px-5 py-5">
        <div className="mx-auto max-w-3xl space-y-5 @container">
          {/* General */}
          <div className="grid gap-1 rounded-xl border bg-muted/30 p-2 @[32rem]:grid-cols-2">
            <button
              title={project.path}
              onClick={handleOpenPath}
              className="group flex min-w-0 w-full items-center gap-3 rounded-md px-2 py-2.5 text-left transition-all hover:bg-muted/50"
            >
              <div className="flex-1 min-w-0">
                <p className="text-xs text-muted-foreground">{t("Path")}</p>
                <p className="mt-0.5 truncate text-sm">{project.path}</p>
              </div>
              <ChevronRight className="size-4 shrink-0 text-muted-foreground transition-colors group-hover:text-foreground" />
            </button>

            <button
              title={project.local_url}
              onClick={handleOpenUrl}
              className="group flex min-w-0 w-full items-center gap-3 rounded-md px-2 py-2.5 text-left transition-all hover:bg-muted/50"
            >
              <div className="flex-1 min-w-0">
                <p className="text-xs text-muted-foreground">{t("Local URL")}</p>
                <p className="mt-0.5 truncate text-sm">{project.local_url}</p>
              </div>
              <ArrowUpRight className="size-4 shrink-0 text-muted-foreground transition-colors group-hover:text-foreground" />
            </button>

            {project.mode === DEV_MODE.NATIVE && (
              <div className="col-span-full min-w-0 divide-y border-t px-2">
                <ProjectServerRow project={project} />
              </div>
            )}
            <div className="col-span-full flex items-center justify-between border-t px-2 pt-2">
              <p className="text-xs text-muted-foreground">{t("Editor")}</p>
              <OpenInIdeButton projectPath={project.path} />
            </div>
          </div>

          {project.mode === DEV_MODE.NATIVE && (
            <div className="space-y-3" key={project.id}>
              <ProjectProcesses id={project.id} />
              <ManualProcesses id={project.id} />
            </div>
          )}
          {hasProjectProcesses(project) && (
            <ProjectProxyNotice key={`notice-${project.id}`} id={project.id} />
          )}

          {/* Versions */}
          {isServedByPhp(project) && (
            <div>
              <h2 className="border-b pb-2 text-sm font-semibold">{t("Versions")}</h2>
              <div className="divide-y divide-border">
                <div className="flex flex-wrap gap-2 items-center justify-between py-2.5">
                  <div className="flex items-center gap-2">
                    <span className="text-sm">PHP</span>
                    {project.php_version === "default" && defaultPhpVersion && (
                      <Badge variant="secondary">{defaultPhpVersion}</Badge>
                    )}
                  </div>
                  <Select value={project.php_version} onValueChange={handlePhpVersionChange}>
                    <SelectTrigger aria-label="PHP" size="sm" className="w-32">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="default">{t("Default")}</SelectItem>
                      {installedPhpVersions.map((v) => (
                        <SelectItem key={v.version} value={v.version}>
                          {v.version}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
              </div>
            </div>
          )}

          {/* The project's own mode (ADR 0025) */}
          <ProjectModeSection project={project} />

          {/* Container mode: the per-project switch (ADR 0017) */}
          <ProjectContainerSection projectId={project.id} mode={project.mode} />

          {/* Laravel Octane in either mode (ADR 0014, ADR 0028) */}
          {!hasProjectProcesses(project) && <ProjectOctaneSection project={project} />}

          {/* Sharing */}
          <div>
            <h2 className="border-b pb-2 text-sm font-semibold">{t("Sharing")}</h2>
            <div className="divide-y divide-border">
              {project.mode === DEV_MODE.NATIVE && (
                <ShareAssets
                  id={id}
                  canStart={tunnelState.status === "idle" || tunnelState.status === "failed"}
                />
              )}
              {/* Public URL */}
              <div className="flex flex-wrap gap-2 items-center justify-between py-2.5">
                <div className="flex items-center gap-2 min-w-0">
                  {tunnelState.status === "running" && <OnAirIndicator />}
                  <span className="text-sm">
                    {tunnelState.status === "running" ? (
                      <button
                        onClick={() => openUrl(tunnelState.url)}
                        className="font-mono text-xs text-primary hover:underline truncate max-w-50 inline-block align-bottom"
                        title={tunnelState.url}
                      >
                        {tunnelState.url.replace("https://", "")}
                      </button>
                    ) : (
                      t("Public URL")
                    )}
                  </span>
                </div>
                <div className="flex items-center gap-1">
                  {tunnelState.status === "running" && (
                    <>
                      <Tooltip>
                        <TooltipTrigger
                          render={
                            <Button
                              variant="ghost"
                              size="icon-xs"
                              aria-label={hasCopiedUrl ? t("Copied!") : t("Copy URL")}
                              onClick={() => copyUrl(tunnelState.url)}
                            >
                              {hasCopiedUrl ? (
                                <Check className="size-3" />
                              ) : (
                                <Copy className="size-3" />
                              )}
                            </Button>
                          }
                        />
                        <TooltipContent>
                          {hasCopiedUrl ? t("Copied!") : t("Copy URL")}
                        </TooltipContent>
                      </Tooltip>
                      <Button
                        variant="ghost"
                        size="xs"
                        onClick={() => stopTunnelMutation.mutate(id)}
                      >
                        <Square className="size-3" />
                        {t("Stop")}
                      </Button>
                    </>
                  )}
                  {tunnelState.status === "stopping" && (
                    <Button variant="ghost" size="xs" disabled>
                      <Loader2 className="size-3 animate-spin" />
                      {t("Stop")}
                    </Button>
                  )}
                  {(tunnelState.status === "idle" || tunnelState.status === "failed") && (
                    <Button
                      variant="ghost"
                      size="xs"
                      onClick={() => startTunnelMutation.mutate(id)}
                    >
                      <Globe className="size-3" />
                      {t("Share")}
                    </Button>
                  )}
                  {tunnelState.status === "starting" && (
                    <Button variant="ghost" size="xs" disabled>
                      <Loader2 className="size-3 animate-spin" />
                      {t("Share")}
                    </Button>
                  )}
                </div>
              </div>

              {/* Password */}
              <div className="flex flex-wrap gap-2 items-center justify-between py-2.5">
                <div className="flex items-center gap-2 min-w-0">
                  <span className="text-sm">{t("Password")}</span>
                  {project.sharing_password && (
                    <span className="font-mono text-xs text-muted-foreground [overflow-wrap:anywhere]">
                      user / {project.sharing_password}
                    </span>
                  )}
                </div>
                <div className="flex items-center gap-1">
                  {project.sharing_password && (
                    <>
                      <Tooltip>
                        <TooltipTrigger
                          render={
                            <Button
                              variant="ghost"
                              size="icon-xs"
                              aria-label={hasCopiedPassword ? t("Copied!") : t("Copy password")}
                              onClick={() => copyPassword(project.sharing_password!)}
                            >
                              {hasCopiedPassword ? (
                                <Check className="size-3" />
                              ) : (
                                <Copy className="size-3" />
                              )}
                            </Button>
                          }
                        />
                        <TooltipContent>
                          {hasCopiedPassword ? t("Copied!") : t("Copy password")}
                        </TooltipContent>
                      </Tooltip>
                      <Tooltip>
                        <TooltipTrigger
                          render={
                            <Button
                              variant="ghost"
                              size="icon-xs"
                              aria-label={t("Regenerate")}
                              disabled={sharingPasswordMutation.isPending}
                              onClick={() =>
                                sharingPasswordMutation.mutate(
                                  { projectId: id, enabled: true },
                                  {
                                    onError: (error) =>
                                      toast.error(
                                        getErrorMessage(error, t("Failed to regenerate password")),
                                      ),
                                  },
                                )
                              }
                            >
                              {sharingPasswordMutation.isPending ? (
                                <Loader2 className="size-3 animate-spin" />
                              ) : (
                                <RefreshCw className="size-3" />
                              )}
                            </Button>
                          }
                        />
                        <TooltipContent>{t("Regenerate")}</TooltipContent>
                      </Tooltip>
                    </>
                  )}
                  <Switch
                    aria-label={t("Password")}
                    size="sm"
                    checked={project.sharing_password !== null}
                    disabled={sharingPasswordMutation.isPending}
                    onCheckedChange={(checked) =>
                      sharingPasswordMutation.mutate(
                        { projectId: id, enabled: checked },
                        {
                          onError: (error) =>
                            toast.error(getErrorMessage(error, t("Failed to update password"))),
                        },
                      )
                    }
                  />
                </div>
              </div>

              {/* Error */}
              {tunnelState.status === "failed" && (
                <div className="py-2.5">
                  <p className="text-xs text-destructive">{tunnelState.error}</p>
                </div>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
