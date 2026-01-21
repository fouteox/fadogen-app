import { FolderPlus, Plus, Folder } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/GlassIconButton";
import { ProjectRow } from "@/components/projects";
import { Button } from "@/components/ui/button";
import {
  Empty,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  EmptyDescription,
} from "@/components/ui/empty";
import type { Project, DeployedProject } from "@/types/project";

interface ProjectsPageProps {
  onSelectProject?: (project: Project) => void;
}

// Mock data for development
const mockProjects: Project[] = [
  {
    id: "1",
    name: "Mon Blog",
    path: "~/Developer/mon-blog",
    framework: "laravel",
    source: "watched",
    isSharing: true,
    isDeployed: true,
    gitRemoteURL: "git@github.com:user/mon-blog.git",
  },
  {
    id: "2",
    name: "E-commerce",
    path: "~/Developer/ecommerce",
    framework: "next",
    source: "watched",
    isSharing: false,
    isDeployed: false,
    gitRemoteURL: "git@github.com:user/ecommerce.git",
  },
  {
    id: "3",
    name: "API Backend",
    path: "~/Developer/api",
    framework: "symfony",
    source: "standalone",
    isSharing: false,
    isDeployed: true,
    gitRemoteURL: null,
  },
  {
    id: "4",
    name: "Dashboard",
    path: "~/Developer/dashboard",
    framework: "vue",
    source: "watched",
    isSharing: false,
    isDeployed: false,
    gitRemoteURL: "git@github.com:user/dashboard.git",
  },
  {
    id: "5",
    name: "Mobile App",
    path: "~/Developer/mobile-app",
    framework: "react",
    source: "standalone",
    isSharing: true,
    isDeployed: false,
    gitRemoteURL: null,
  },
];

const mockOrphanedDeployed: DeployedProject[] = [
  {
    id: "d1",
    name: "Legacy API",
    deploymentStatus: "deployed",
    gitRemoteURL: "git@github.com:user/legacy-api.git",
  },
];

export function ProjectsPage({ onSelectProject }: ProjectsPageProps) {
  const validProjects = mockProjects;
  const orphanedDeployed = mockOrphanedDeployed;
  const hasNoProjects =
    validProjects.length === 0 && orphanedDeployed.length === 0;

  const toolbarActions = (
    <>
      <GlassIconButton onClick={() => {}} title="Manage Directories">
        <Folder className="size-5" />
      </GlassIconButton>
      <GlassIconButton onClick={() => {}} title="New Project">
        <Plus className="size-5" />
      </GlassIconButton>
    </>
  );

  if (hasNoProjects) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title="Projects" actions={toolbarActions} />
        <Empty>
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <FolderPlus />
            </EmptyMedia>
            <EmptyTitle>No Projects</EmptyTitle>
            <EmptyDescription>
              Add a directory to watch for projects
            </EmptyDescription>
          </EmptyHeader>
          <Button variant="outline" onClick={() => {}}>
            Manage Directories
          </Button>
        </Empty>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="Projects" actions={toolbarActions} />
      <div className="flex-1 overflow-y-auto">
        {/* Deployed (Remote Only) section */}
        {orphanedDeployed.length > 0 && (
          <ProjectSection title="Deployed (Remote Only)">
            {orphanedDeployed.map((deployed) => (
              <ProjectRow
                key={deployed.id}
                variant="deployed"
                project={deployed}
                onClick={() => {
                  onSelectProject?.({
                    id: deployed.id,
                    name: deployed.name,
                    path: "",
                    framework: null,
                    isDeployed: deployed.deploymentStatus === "deployed",
                    gitRemoteURL: deployed.gitRemoteURL,
                  });
                }}
              />
            ))}
          </ProjectSection>
        )}

        {/* Local Projects section */}
        {validProjects.length > 0 && (
          <ProjectSection title="Local Projects">
            {validProjects.map((project) => (
              <ProjectRow
                key={project.id}
                variant="local"
                project={project}
                onClick={() => onSelectProject?.(project)}
              />
            ))}
          </ProjectSection>
        )}
      </div>
    </div>
  );
}

function ProjectSection({
  title,
  children,
}: {
  title: string;
  children: React.ReactNode;
}) {
  return (
    <section className="py-2">
      <h2 className="px-4 py-2 text-xs font-medium uppercase text-muted-foreground">
        {title}
      </h2>
      <div className="flex flex-col">{children}</div>
    </section>
  );
}
