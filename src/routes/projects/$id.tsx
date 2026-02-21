import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/toolbar";
import { useProjects, useUpdateProject, useSetSharingPassword } from "@/hooks/queries/use-projects";
import { usePhpVersions } from "@/hooks/queries/use-php";
import { useNodeVersions } from "@/hooks/queries/use-node";
import { projectQueries } from "@/lib/queries/projects";
import { phpQueries } from "@/lib/queries/php";
import { nodeQueries } from "@/lib/queries/node";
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

export const Route = createFileRoute("/projects/$id")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.ensureQueryData(projectQueries.list()),
      queryClient.ensureQueryData(phpQueries.versions()),
      queryClient.ensureQueryData(nodeQueries.versions()),
    ]),
  component: ProjectDetailPage,
});

function ProjectDetailPage() {
  const { t } = useTranslation();
  const { id } = Route.useParams();
  const { data: projects = [] } = useProjects();
  const updateProjectMutation = useUpdateProject();
  const project = projects.find((p) => p.id === id);

  const { data: phpVersions = [] } = usePhpVersions();
  const { data: nodeVersions = [] } = useNodeVersions();

  const tunnelState = useTunnelState(id);
  const startTunnelMutation = useStartTunnel();
  const stopTunnelMutation = useStopTunnel();

  const { hasCopied: hasCopiedUrl, copy: copyUrl } = useCopyToClipboard();
  const { hasCopied: hasCopiedPassword, copy: copyPassword } = useCopyToClipboard();
  const sharingPasswordMutation = useSetSharingPassword();

  if (!project) {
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

  const handleNodeVersionChange = async (value: string | null) => {
    if (!value) return;
    try {
      await updateProjectMutation.mutateAsync({ id: project.id, nodeVersion: value });
      toast.success(t("Node version updated"));
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to update Node version")));
    }
  };

  const installedPhpVersions = phpVersions.filter((v) => v.is_installed);
  const installedNodeVersions = nodeVersions.filter((v) => v.is_installed);
  const defaultPhpVersion = phpVersions.find((v) => v.is_default)?.version ?? null;
  const defaultNodeVersion = nodeVersions.find((v) => v.is_default)?.major ?? null;

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={project.name} showBack />
      <div className="flex-1 overflow-y-auto px-6 py-6">
        <div className="space-y-8">
          {/* General */}
          <div className="space-y-1">
            <button
              onClick={handleOpenPath}
              className="group -mx-2 flex w-full items-center gap-3 rounded-md px-2 py-3.5 text-left transition-all hover:bg-muted/50"
            >
              <div className="flex-1 min-w-0">
                <p className="text-xs text-muted-foreground">{t("Path")}</p>
                <p className="mt-0.5 truncate text-sm">{project.path}</p>
              </div>
              <ChevronRight className="size-4 shrink-0 text-muted-foreground opacity-0 transition-all group-hover:opacity-100" />
            </button>

            <button
              onClick={handleOpenUrl}
              className="group -mx-2 flex w-full items-center gap-3 rounded-md px-2 py-3.5 text-left transition-all hover:bg-muted/50"
            >
              <div className="flex-1 min-w-0">
                <p className="text-xs text-muted-foreground">{t("Local URL")}</p>
                <p className="mt-0.5 truncate text-sm">{project.local_url}</p>
              </div>
              <ArrowUpRight className="size-4 shrink-0 text-muted-foreground opacity-0 transition-all group-hover:opacity-100" />
            </button>

            <div className="-mx-2 flex items-center justify-between px-2 py-3.5">
              <p className="text-xs text-muted-foreground">{t("Editor")}</p>
              <OpenInIdeButton projectPath={project.path} />
            </div>
          </div>

          {/* Versions */}
          <div>
            <h2 className="mb-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">
              {t("Versions")}
            </h2>
            <div className="divide-y divide-border">
              <div className="flex items-center justify-between py-3.5">
                <div className="flex items-center gap-2">
                  <span className="text-sm">PHP</span>
                  {project.php_version === "default" && defaultPhpVersion && (
                    <Badge variant="secondary">{defaultPhpVersion}</Badge>
                  )}
                </div>
                <Select value={project.php_version} onValueChange={handlePhpVersionChange}>
                  <SelectTrigger size="sm" className="w-28">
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

              <div className="flex items-center justify-between py-3.5">
                <div className="flex items-center gap-2">
                  <span className="text-sm">Node.js</span>
                  {project.node_version === "default" && defaultNodeVersion && (
                    <Badge variant="secondary">{defaultNodeVersion}</Badge>
                  )}
                </div>
                <Select value={project.node_version} onValueChange={handleNodeVersionChange}>
                  <SelectTrigger size="sm" className="w-28">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="default">{t("Default")}</SelectItem>
                    {installedNodeVersions.map((v) => (
                      <SelectItem key={v.major} value={v.major}>
                        {v.major}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            </div>
          </div>

          {/* Sharing */}
          <div>
            <h2 className="mb-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">
              {t("Sharing")}
            </h2>
            <div className="divide-y divide-border">
              {/* Public URL */}
              <div className="flex items-center justify-between py-3.5">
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
              <div className="flex items-center justify-between py-3.5">
                <div className="flex items-center gap-2 min-w-0">
                  <span className="text-sm">{t("Password")}</span>
                  {project.sharing_password && (
                    <span className="font-mono text-xs text-muted-foreground">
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
                <div className="py-3.5">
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
