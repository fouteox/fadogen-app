import { Outlet, createRootRouteWithContext } from "@tanstack/react-router";
import type { QueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { isMacOS } from "@/lib/platform";
import { ErrorFallback } from "@/components/error-fallback";
import {
  Sidebar,
  SidebarContent,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarInset,
  SidebarMenu,
  SidebarMenuItem,
  SidebarNavButton,
  SidebarProvider,
  SidebarSeparator,
} from "@/components/ui/sidebar";
import { TeamSelector } from "@/components/teams/team-selector";
import {
  LayoutDashboard,
  Globe,
  Puzzle,
  Database,
  Gauge,
  Radio,
  Search,
  HardDrive,
  Mail,
  Settings,
  Server,
} from "lucide-react";
import { PhpIcon, JavaScriptIcon } from "@/components/icons";
import { OnboardingModal } from "@/components/onboarding/onboarding-modal";
import { NoTeamsGuard } from "@/components/teams/no-teams-guard";

interface RouterContext {
  queryClient: QueryClient;
}

export const Route = createRootRouteWithContext<RouterContext>()({
  component: RootLayout,
  errorComponent: ErrorFallback,
});

function RootLayout() {
  return (
    <>
      <OnboardingModal />
      <NoTeamsGuard />
      <SidebarProvider>
        <div className="flex h-full py-2 pl-2">
          <AppSidebar />
        </div>
        <div className="flex min-h-0 flex-1 flex-col pb-2">
          <SidebarInset>
            <Outlet />
          </SidebarInset>
        </div>
      </SidebarProvider>
    </>
  );
}

function AppSidebar() {
  const { t } = useTranslation();
  const macOS = isMacOS();

  return (
    <Sidebar>
      <div data-tauri-drag-region className={`${macOS ? "h-8" : "h-2"} w-full shrink-0`} />

      <SidebarHeader className="px-2">
        <TeamSelector />
      </SidebarHeader>

      <SidebarContent>
        {/* Standalone */}
        <SidebarGroup>
          <SidebarGroupContent>
            <SidebarMenu>
              <SidebarMenuItem>
                <SidebarNavButton to="/">
                  <LayoutDashboard />
                  <span>{t("Dashboard")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarNavButton to="/projects">
                  <Globe />
                  <span>{t("Projects")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>

        {/* Production */}
        <SidebarGroup>
          <SidebarGroupLabel>{t("Production")}</SidebarGroupLabel>
          <SidebarGroupContent>
            <SidebarMenu>
              <SidebarMenuItem>
                <SidebarNavButton to="/integrations">
                  <Puzzle />
                  <span>{t("Integrations")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarNavButton to="/servers">
                  <Server />
                  <span>{t("Servers")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>

        {/* Development */}
        <SidebarGroup>
          <SidebarGroupLabel>{t("Development")}</SidebarGroupLabel>
          <SidebarGroupContent>
            <SidebarMenu>
              <SidebarMenuItem>
                <SidebarNavButton to="/php">
                  <PhpIcon />
                  <span>{t("PHP")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarNavButton to="/js">
                  <JavaScriptIcon />
                  <span>{t("Node.js & Bun")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarNavButton to="/databases">
                  <Database />
                  <span>{t("Databases")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarNavButton to="/caches">
                  <Gauge />
                  <span>{t("Caches")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarNavButton to="/reverb">
                  <Radio />
                  <span>{t("Reverb")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarNavButton to="/typesense">
                  <Search />
                  <span>{t("Typesense")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarNavButton to="/garage">
                  <HardDrive />
                  <span>{t("Garage")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarNavButton to="/mail">
                  <Mail />
                  <span>{t("Mail")}</span>
                </SidebarNavButton>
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
                <SidebarNavButton to="/settings">
                  <Settings />
                  <span>{t("Settings")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>
      </SidebarContent>
    </Sidebar>
  );
}
