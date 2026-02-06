import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";
import { useProjectsStore } from "@/stores/projects";
import { usePhpStore } from "@/stores/php";
import { useJsStore } from "@/stores/js";
import { revealItemInDir, openUrl } from "@tauri-apps/plugin-opener";
import { ChevronRight, ArrowUpRight } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { toast } from "sonner";
import { getErrorMessage } from "@/lib/utils";
import { OpenInIdeButton } from "@/components/OpenInIdeButton";

export const Route = createFileRoute("/projects/$id")({
  component: ProjectDetailPage,
});

function ProjectDetailPage() {
  const { t } = useTranslation();
  const { id } = Route.useParams();
  const projects = useProjectsStore((state) => state.projects);
  const updateProject = useProjectsStore((state) => state.updateProject);
  const project = projects.find((p) => p.id === id);

  const phpVersions = usePhpStore((state) => state.versions);
  const nodeVersions = useJsStore((state) => state.versions);

  if (!project) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Project Not Found")} showBack />
        <div className="flex flex-1 items-center justify-center px-4">
          <p className="text-sm text-muted-foreground">
            {t("The project with ID \"{{id}}\" was not found.", { id })}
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
      await updateProject(project.id, value, undefined);
      toast.success(t("PHP version updated"));
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to update PHP version")));
    }
  };

  const handleNodeVersionChange = async (value: string | null) => {
    if (!value) return;
    try {
      await updateProject(project.id, undefined, value);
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
                      <SelectItem key={v.version} value={v.version}>{v.version}</SelectItem>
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
                      <SelectItem key={v.major} value={v.major}>{v.major}</SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            </div>
          </div>

        </div>
      </div>
    </div>
  );
}
