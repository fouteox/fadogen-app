import { useState } from "react";
import { useIsMacOS } from "@/hooks/use-platform";
import {
  Sidebar,
  SidebarContent,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarInset,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
  SidebarSeparator,
} from "@/components/ui/sidebar";
import {
  Globe,
  Server,
  Puzzle,
  Database,
  Gauge,
  AudioWaveform,
  Search,
  HardDrive,
  Mail,
  Settings,
  FileCode2,
  Code2,
} from "lucide-react";
import {
  ProjectsPage,
  ProjectDetailPage,
  ServersPage,
  IntegrationsPage,
  PhpPage,
  JsPage,
  DatabasesPage,
  CachesPage,
  ReverbPage,
  TypesensePage,
  GaragePage,
  MailPage,
  CaddyPage,
  SettingsPage,
} from "@/pages";
import { Toolbar } from "@/components/Toolbar";
import type { Project } from "@/types/project";

type PageId =
  | "projects"
  | "servers"
  | "integrations"
  | "php"
  | "js"
  | "databases"
  | "caches"
  | "reverb"
  | "typesense"
  | "garage"
  | "mail"
  | "caddy"
  | "settings";

const pages: Record<PageId, { component: React.ComponentType; title: string }> = {
  projects: { component: ProjectsPage, title: "Projects" },
  servers: { component: ServersPage, title: "Servers" },
  integrations: { component: IntegrationsPage, title: "Integrations" },
  php: { component: PhpPage, title: "PHP" },
  js: { component: JsPage, title: "Node.js & Bun" },
  databases: { component: DatabasesPage, title: "Databases" },
  caches: { component: CachesPage, title: "Caches" },
  reverb: { component: ReverbPage, title: "Reverb" },
  typesense: { component: TypesensePage, title: "Typesense" },
  garage: { component: GaragePage, title: "Garage" },
  mail: { component: MailPage, title: "Mail" },
  caddy: { component: CaddyPage, title: "Caddy" },
  settings: { component: SettingsPage, title: "Settings" },
};

function App() {
  const isMacOS = useIsMacOS();
  const [currentPage, setCurrentPage] = useState<PageId>("projects");
  const [selectedProject, setSelectedProject] = useState<Project | null>(null);

  const { title: currentTitle } = pages[currentPage];

  const navigateTo = (page: PageId) => {
    setCurrentPage(page);
    setSelectedProject(null);
  };

  return (
    <SidebarProvider
      className="h-full app-background"
      style={{
        "--sidebar-width": "200px",
      } as React.CSSProperties}
    >
      {/* Sidebar wrapper avec padding */}
      <div className="flex h-full p-2">
        <Sidebar collapsible="none" className="sidebar-panel rounded-xl">
          {/* Zone de drag pour déplacer la fenêtre (plus grande sur macOS pour les traffic lights) */}
          <div data-tauri-drag-region className={`${isMacOS ? "h-8" : "h-2"} w-full shrink-0`} />
          <SidebarContent>
            {/* Standalone */}
            <SidebarGroup>
              <SidebarGroupContent>
                <SidebarMenu>
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "projects"}
                      onClick={() => navigateTo("projects")}
                    >
                      <Globe />
                      <span>Projects</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>

            {/* Production */}
            <SidebarGroup>
              <SidebarGroupLabel className="px-1">Production</SidebarGroupLabel>
              <SidebarGroupContent>
                <SidebarMenu className="pl-1">
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "servers"}
                      onClick={() => navigateTo("servers")}
                    >
                      <Server />
                      <span>Servers</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "integrations"}
                      onClick={() => navigateTo("integrations")}
                    >
                      <Puzzle />
                      <span>Integrations</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>

            {/* Development */}
            <SidebarGroup>
              <SidebarGroupLabel className="px-1">Development</SidebarGroupLabel>
              <SidebarGroupContent>
                <SidebarMenu className="pl-1">
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "php"}
                      onClick={() => navigateTo("php")}
                    >
                      <FileCode2 />
                      <span>PHP</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "js"}
                      onClick={() => navigateTo("js")}
                    >
                      <Code2 />
                      <span>Node.js & Bun</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "databases"}
                      onClick={() => navigateTo("databases")}
                    >
                      <Database />
                      <span>Databases</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "caches"}
                      onClick={() => navigateTo("caches")}
                    >
                      <Gauge />
                      <span>Caches</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "reverb"}
                      onClick={() => navigateTo("reverb")}
                    >
                      <AudioWaveform />
                      <span>Reverb</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "typesense"}
                      onClick={() => navigateTo("typesense")}
                    >
                      <Search />
                      <span>Typesense</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "garage"}
                      onClick={() => navigateTo("garage")}
                    >
                      <HardDrive />
                      <span>Garage</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "mail"}
                      onClick={() => navigateTo("mail")}
                    >
                      <Mail />
                      <span>Mail</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "caddy"}
                      onClick={() => navigateTo("caddy")}
                    >
                      <span>C</span>
                      <span>Caddy</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>

            <SidebarSeparator />

            {/* Settings */}
            <SidebarGroup>
              <SidebarGroupContent>
                <SidebarMenu>
                  <SidebarMenuItem>
                    <SidebarMenuButton
                      isActive={currentPage === "settings"}
                      onClick={() => navigateTo("settings")}
                    >
                      <Settings />
                      <span>Settings</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                </SidebarMenu>
              </SidebarGroupContent>
            </SidebarGroup>
          </SidebarContent>
        </Sidebar>
      </div>

      {/* Contenu principal */}
      <SidebarInset>
        {currentPage === "projects" && selectedProject ? (
          <>
            <Toolbar
              title={selectedProject.name}
              onBack={() => setSelectedProject(null)}
            />
            <ProjectDetailPage project={selectedProject} />
          </>
        ) : (
          <>
            <Toolbar title={currentTitle} />
            {currentPage === "projects" ? (
              <ProjectsPage onSelectProject={setSelectedProject} />
            ) : (
              (() => {
                const { component: PageComponent } = pages[currentPage];
                return <PageComponent />;
              })()
            )}
          </>
        )}
      </SidebarInset>
    </SidebarProvider>
  );
}

export default App;
