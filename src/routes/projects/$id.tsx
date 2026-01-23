import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/projects/$id")({
  component: ProjectDetailPage,
});

// Mock data for development (same as projects/index.tsx)
const mockProjects = [
  {
    id: "1",
    name: "Mon Blog",
    path: "~/Developer/mon-blog",
    framework: "laravel",
  },
  {
    id: "2",
    name: "E-commerce",
    path: "~/Developer/ecommerce",
    framework: "next",
  },
  {
    id: "3",
    name: "API Backend",
    path: "~/Developer/api",
    framework: "symfony",
  },
  {
    id: "4",
    name: "Dashboard",
    path: "~/Developer/dashboard",
    framework: "vue",
  },
  {
    id: "5",
    name: "Mobile App",
    path: "~/Developer/mobile-app",
    framework: "react",
  },
  {
    id: "d1",
    name: "Legacy API",
    path: "",
    framework: null,
  },
];

function ProjectDetailPage() {
  const { id } = Route.useParams();
  const project = mockProjects.find((p) => p.id === id);

  if (!project) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title="Project Not Found" showBack />
        <div className="flex-1 p-4">
          <p className="text-muted-foreground">
            The project with ID "{id}" was not found.
          </p>
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={project.name} showBack />
      <div className="flex-1 p-4">
        <div className="flex flex-col gap-4">
          <div className="flex flex-col gap-1">
            <span className="text-sm text-muted-foreground">Path</span>
            <span className="font-mono text-sm">{project.path || "N/A"}</span>
          </div>
          <div className="flex flex-col gap-1">
            <span className="text-sm text-muted-foreground">Framework</span>
            <span className="capitalize">{project.framework || "Unknown"}</span>
          </div>
          <p className="text-muted-foreground">
            Project details coming soon...
          </p>
        </div>
      </div>
    </div>
  );
}
