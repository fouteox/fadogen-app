import { Card, CardContent } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { ExternalLink, FolderOpen } from "lucide-react";
import type { Project, PhpVersion } from "@/types";

interface ProjectCardProps {
  project: Project;
  phpVersions: PhpVersion[];
  onOpenUrl: (url: string) => void;
  onOpenFolder: (path: string) => void;
  onChangePhp: (projectId: string, version: string) => void;
}

export function ProjectCard({
  project,
  phpVersions,
  onOpenUrl,
  onOpenFolder,
  onChangePhp,
}: ProjectCardProps) {
  return (
    <Card>
      <CardContent className="flex items-center justify-between p-4">
        <div className="flex flex-col gap-1">
          <span className="font-medium">{project.name}</span>
          <span className="text-sm text-muted-foreground">
            {project.local_url}
          </span>
        </div>
        <div className="flex items-center gap-2">
          <Select
            value={project.php_version}
            onValueChange={(v) => onChangePhp(project.id, v)}
          >
            <SelectTrigger className="w-24">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {phpVersions
                .filter((v) => v.is_installed)
                .map((v) => (
                  <SelectItem key={v.version} value={v.version}>
                    PHP {v.short}
                  </SelectItem>
                ))}
            </SelectContent>
          </Select>
          <Badge variant="secondary">PHP {project.php_version}</Badge>
          <Button
            size="icon"
            variant="ghost"
            onClick={() => onOpenUrl(project.local_url)}
          >
            <ExternalLink className="size-4" />
          </Button>
          <Button
            size="icon"
            variant="ghost"
            onClick={() => onOpenFolder(project.path)}
          >
            <FolderOpen className="size-4" />
          </Button>
        </div>
      </CardContent>
    </Card>
  );
}
