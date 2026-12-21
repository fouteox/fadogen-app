import { Outlet, createRootRouteWithContext } from "@tanstack/react-router";
import { useIsMutating, type QueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { isMacOS } from "@/lib/platform";
import { setupKey } from "@/lib/toolchains";
import { Spinner } from "@/components/ui/spinner";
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
import { GoIcon, PhpIcon, JavaScriptIcon, RustIcon } from "@/components/icons";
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
        <AppSidebar />
        <SidebarInset>
          <Outlet />
        </SidebarInset>
      </SidebarProvider>
    </>
  );
}

function AppSidebar() {
  const { t } = useTranslation();
  const macOS = isMacOS();
  const preparingRust = useIsMutating({ mutationKey: setupKey("rust") }) > 0;
  const preparingGo = useIsMutating({ mutationKey: setupKey("go") }) > 0;

  return (
    <Sidebar role="navigation" aria-label={t("Navigation")}>
      {/* Clearance for the traffic lights, which overlay the sidebar on macOS. */}
      {macOS && <div data-tauri-drag-region className="h-8 w-full shrink-0" />}

      <SidebarHeader className="py-1">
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

        {/* Languages */}
        <SidebarGroup>
          <SidebarGroupLabel>{t("Languages")}</SidebarGroupLabel>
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
                  <span>{t("JavaScript")}</span>
                </SidebarNavButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarNavButton to="/rust" aria-busy={preparingRust}>
                  <RustIcon />
                  <span>{t("Rust")}</span>
                  {preparingRust && <Spinner className="ml-auto text-info" />}
                </SidebarNavButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarNavButton to="/go" aria-busy={preparingGo}>
                  <GoIcon />
                  <span>{t("Go")}</span>
                  {preparingGo && <Spinner className="ml-auto text-info" />}
                </SidebarNavButton>
              </SidebarMenuItem>
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>

        <SidebarGroup>
          <SidebarGroupLabel>{t("Services")}</SidebarGroupLabel>
          <SidebarGroupContent>
            <SidebarMenu>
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
