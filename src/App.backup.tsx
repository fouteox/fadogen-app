import { useState, useEffect, useCallback } from "react";
import { Header } from "@/components/header";
import { ProjectList } from "@/components/project-list";
import { SecretInput } from "@/components/secret-input";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Separator } from "@/components/ui/separator";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { FolderPlus, Trash2, Star, Download, Loader2 } from "lucide-react";
import { useTauriEvent } from "@/hooks/use-tauri-events";
import * as api from "@/lib/api";
import type { Project, PhpVersion, WatchedDirectory, CaddyStatus, DownloadProgress } from "@/types";

function App() {
  // State
  const [projects, setProjects] = useState<Project[]>([]);
  const [phpVersions, setPhpVersions] = useState<PhpVersion[]>([]);
  const [watchedDirs, setWatchedDirs] = useState<WatchedDirectory[]>([]);
  const [caddyStatus, setCaddyStatus] = useState<CaddyStatus>("stopped");
  const [defaultPhp, setDefaultPhp] = useState<string>("");
  const [isLoading, setIsLoading] = useState(false);
  const [downloadProgress, setDownloadProgress] = useState<DownloadProgress | null>(null);

  // Load initial data
  useEffect(() => {
    const loadData = async () => {
      try {
        const [projectsData, phpData, dirsData, statusData, defaultPhpData] =
          await Promise.all([
            api.listProjects(),
            api.listPhpVersions(),
            api.listWatchedDirectories(),
            api.getCaddyStatus(),
            api.getDefaultPhpVersion(),
          ]);
        setProjects(projectsData);
        setPhpVersions(phpData);
        setWatchedDirs(dirsData);
        setCaddyStatus(statusData);
        setDefaultPhp(defaultPhpData);
      } catch (error) {
        console.error("Failed to load data:", error);
      }
    };
    loadData();
  }, []);

  // Tauri event handlers
  const handleProjectCreated = useCallback((project: Project) => {
    setProjects((prev) => [...prev, project]);
  }, []);

  const handleProjectDeleted = useCallback((id: string) => {
    setProjects((prev) => prev.filter((p) => p.id !== id));
  }, []);

  useTauriEvent("project-created", handleProjectCreated);
  useTauriEvent("project-deleted", handleProjectDeleted);

  // PHP download event handlers
  const handleDownloadProgress = useCallback((progress: DownloadProgress) => {
    setDownloadProgress(progress);
  }, []);

  const handleDownloadComplete = useCallback(async () => {
    setDownloadProgress(null);
    // Refresh PHP versions list
    const phpData = await api.listPhpVersions();
    setPhpVersions(phpData);
  }, []);

  useTauriEvent("php-download-progress", handleDownloadProgress);
  useTauriEvent("php-download-complete", handleDownloadComplete);

  // Actions
  const handleStart = async () => {
    console.info("[App] Starting Caddy...");
    setIsLoading(true);
    try {
      await api.startCaddy();
      setCaddyStatus("running");
      console.info("[App] Caddy started successfully");
    } catch (error) {
      console.error("[App] Failed to start Caddy:", error);
    } finally {
      setIsLoading(false);
    }
  };

  const handleStop = async () => {
    console.info("[App] Stopping services...");
    setIsLoading(true);
    try {
      await api.stopCaddy();
      console.info("[App] Caddy stopped");
      await api.stopAllPhpFpm();
      console.info("[App] PHP-FPM stopped");
      setCaddyStatus("stopped");
    } catch (error) {
      console.error("[App] Failed to stop:", error);
    } finally {
      setIsLoading(false);
    }
  };

  const handleOpenUrl = async (url: string) => {
    try {
      const { openUrl } = await import("@tauri-apps/plugin-opener");
      await openUrl(url);
    } catch (error) {
      console.error("Failed to open URL:", error);
    }
  };

  const handleOpenFolder = async (path: string) => {
    try {
      const { revealItemInDir } = await import("@tauri-apps/plugin-opener");
      await revealItemInDir(path);
    } catch (error) {
      console.error("Failed to open folder:", error);
    }
  };

  const handleChangePhp = async (projectId: string, version: string) => {
    try {
      const updated = await api.updateProject(projectId, version);
      setProjects((prev) =>
        prev.map((p) => (p.id === projectId ? updated : p))
      );
    } catch (error) {
      console.error("Failed to update project:", error);
    }
  };

  const handleSetDefaultPhp = async (version: string) => {
    try {
      await api.setDefaultPhpVersion(version);
      setDefaultPhp(version);
    } catch (error) {
      console.error("Failed to set default PHP:", error);
    }
  };

  const handleDownloadPhp = async (version: string) => {
    try {
      await api.downloadPhpVersion(version);
    } catch (error) {
      console.error("Failed to download PHP:", error);
      setDownloadProgress(null);
    }
  };

  const handleRemovePhp = async (version: string) => {
    try {
      await api.removePhpVersion(version);
      const phpData = await api.listPhpVersions();
      setPhpVersions(phpData);
    } catch (error) {
      console.error("Failed to remove PHP:", error);
    }
  };

  const handleAddWatchedDir = async () => {
    try {
      const dir = await api.pickAndWatchDirectory();
      setWatchedDirs((prev) => [...prev, dir]);
      // Reload projects as new ones may have been created
      const projectsData = await api.listProjects();
      setProjects(projectsData);
    } catch (error) {
      console.error("Failed to add watched directory:", error);
    }
  };

  const handleRemoveWatchedDir = async (id: string) => {
    try {
      await api.removeWatchedDirectory(id);
      setWatchedDirs((prev) => prev.filter((d) => d.id !== id));
      // Reload projects as some may have been deleted
      const projectsData = await api.listProjects();
      setProjects(projectsData);
    } catch (error) {
      console.error("Failed to remove watched directory:", error);
    }
  };

  return (
    <div className="flex h-screen flex-col">
      <Header
        caddyStatus={caddyStatus}
        onStart={handleStart}
        onStop={handleStop}
        isLoading={isLoading}
      />

      <Tabs defaultValue="projects" className="flex-1">
        <div className="border-b px-4">
          <TabsList className="h-10">
            <TabsTrigger value="projects">Projects</TabsTrigger>
            <TabsTrigger value="php">PHP</TabsTrigger>
            <TabsTrigger value="settings">Settings</TabsTrigger>
          </TabsList>
        </div>

        <div className="flex-1 overflow-auto p-4">
          {/* Projects Tab */}
          <TabsContent value="projects" className="mt-0">
            <ProjectList
              projects={projects}
              phpVersions={phpVersions}
              onOpenUrl={handleOpenUrl}
              onOpenFolder={handleOpenFolder}
              onChangePhp={handleChangePhp}
            />
          </TabsContent>

          {/* PHP Tab */}
          <TabsContent value="php" className="mt-0">
            <Card>
              <CardHeader>
                <CardTitle>PHP Versions</CardTitle>
              </CardHeader>
              <CardContent className="flex flex-col gap-3">
                {phpVersions.map((v) => (
                  <div
                    key={v.version}
                    className="flex items-center justify-between rounded-md border p-3"
                  >
                    <div className="flex items-center gap-3">
                      <span className="font-medium">PHP {v.version}</span>
                      {v.is_default && (
                        <Badge variant="secondary">
                          <Star className="mr-1 size-3" />
                          Default
                        </Badge>
                      )}
                    </div>
                    <div className="flex items-center gap-2">
                      {!v.is_installed ? (
                        downloadProgress?.version === v.version ? (
                          <div className="flex items-center gap-2">
                            <Loader2 className="size-4 animate-spin" />
                            <span className="text-sm text-muted-foreground">
                              {downloadProgress.percentage}%
                            </span>
                          </div>
                        ) : (
                          <Button
                            size="sm"
                            variant="outline"
                            onClick={() => handleDownloadPhp(v.version)}
                            disabled={downloadProgress !== null}
                          >
                            <Download className="mr-1.5 size-4" />
                            Download
                          </Button>
                        )
                      ) : (
                        <>
                          <Badge
                            variant={
                              v.fpm_status === "running" ? "default" : "outline"
                            }
                          >
                            {v.fpm_status}
                          </Badge>
                          {!v.is_default && (
                            <Button
                              size="icon"
                              variant="ghost"
                              onClick={() => handleRemovePhp(v.version)}
                            >
                              <Trash2 className="size-4" />
                            </Button>
                          )}
                        </>
                      )}
                    </div>
                  </div>
                ))}
              </CardContent>
            </Card>
          </TabsContent>

          {/* Settings Tab */}
          <TabsContent value="settings" className="mt-0 space-y-6">
            {/* Default PHP Version */}
            <Card>
              <CardHeader>
                <CardTitle>Default PHP Version</CardTitle>
              </CardHeader>
              <CardContent>
                <Select value={defaultPhp} onValueChange={handleSetDefaultPhp}>
                  <SelectTrigger className="w-48">
                    <SelectValue placeholder="Select version" />
                  </SelectTrigger>
                  <SelectContent>
                    {phpVersions.map((v) => (
                      <SelectItem key={v.version} value={v.version}>
                        PHP {v.version}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </CardContent>
            </Card>

            <Separator />

            {/* Watched Directories */}
            <Card>
              <CardHeader className="flex flex-row items-center justify-between">
                <CardTitle>Watched Directories</CardTitle>
                <Button size="sm" onClick={handleAddWatchedDir}>
                  <FolderPlus className="mr-1.5 size-4" />
                  Add Directory
                </Button>
              </CardHeader>
              <CardContent>
                {watchedDirs.length === 0 ? (
                  <p className="text-sm text-muted-foreground">
                    No watched directories. Add one to auto-discover projects.
                  </p>
                ) : (
                  <div className="flex flex-col gap-2">
                    {watchedDirs.map((dir) => (
                      <div
                        key={dir.id}
                        className="flex items-center justify-between rounded-md border p-3"
                      >
                        <span className="text-sm font-mono">{dir.path}</span>
                        <Button
                          size="icon"
                          variant="ghost"
                          onClick={() => handleRemoveWatchedDir(dir.id)}
                        >
                          <Trash2 className="size-4" />
                        </Button>
                      </div>
                    ))}
                  </div>
                )}
              </CardContent>
            </Card>

            <Separator />

            {/* Secret Storage Test */}
            <SecretInput />
          </TabsContent>
        </div>
      </Tabs>
    </div>
  );
}

export default App;
