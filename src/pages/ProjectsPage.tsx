import type { Project } from "@/types/project";

interface ProjectsPageProps {
  onSelectProject: (project: Project) => void;
}

const mockProjects: Project[] = [
  { id: "1", name: "Mon Blog", path: "~/Developer/mon-blog", framework: "laravel" },
  { id: "2", name: "E-commerce", path: "~/Developer/ecommerce", framework: "next" },
  { id: "3", name: "API Backend", path: "~/Developer/api", framework: "symfony" },
  { id: "4", name: "Dashboard", path: "~/Developer/dashboard", framework: "vue" },
];

const frameworkColors: Record<Project["framework"], string> = {
  laravel: "bg-red-500/10 text-red-600 dark:text-red-400",
  symfony: "bg-purple-500/10 text-purple-600 dark:text-purple-400",
  react: "bg-cyan-500/10 text-cyan-600 dark:text-cyan-400",
  vue: "bg-green-500/10 text-green-600 dark:text-green-400",
  next: "bg-neutral-500/10 text-neutral-600 dark:text-neutral-400",
  nuxt: "bg-emerald-500/10 text-emerald-600 dark:text-emerald-400",
  svelte: "bg-orange-500/10 text-orange-600 dark:text-orange-400",
};

export function ProjectsPage({ onSelectProject }: ProjectsPageProps) {
  return (
    <div className="flex-1 p-4">
      <div className="flex flex-col gap-2">
        {mockProjects.map((project) => (
          <button
            key={project.id}
            onClick={() => onSelectProject(project)}
            className="flex items-center justify-between rounded-lg border p-4 text-left hover:bg-muted/50 transition-colors"
          >
            <div className="flex flex-col gap-1">
              <span className="font-medium">{project.name}</span>
              <span className="text-sm text-muted-foreground">{project.path}</span>
            </div>
            <span className={`rounded-full px-2 py-1 text-xs ${frameworkColors[project.framework]}`}>
              {project.framework}
            </span>
          </button>
        ))}
      </div>
    </div>
  );
}
