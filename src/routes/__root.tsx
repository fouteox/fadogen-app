import { Outlet, createRootRoute, Link } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useIsMacOS } from "@/hooks/use-platform";
import {
  Sidebar,
  SidebarContent,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarInset,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
  SidebarSeparator,
} from "@/components/ui/sidebar";
import { TeamSelector } from "@/components/teams/team-selector";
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
} from "lucide-react";
import { PhpIcon, CaddyIcon, JavaScriptIcon } from "@/components/icons";
import { OnboardingModal } from "@/components/onboarding/onboarding-modal";

export const Route = createRootRoute({
  component: RootLayout,
});

function RootLayout() {
  return (
    <>
      <OnboardingModal />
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
  const isMacOS = useIsMacOS();

  return (
    <Sidebar>
      <div
        data-tauri-drag-region
        className={`${isMacOS ? "h-8" : "h-2"} w-full shrink-0`}
      />

      <SidebarHeader className="px-2">
        <TeamSelector />
      </SidebarHeader>

      <SidebarContent>
        {/* Standalone */}
        <SidebarGroup>
          <SidebarGroupContent>
            <SidebarMenu>
              <SidebarMenuItem>
                <SidebarMenuButton render={<Link to="/projects" />}>
                  <Globe />
                  <span>{t("Projects")}</span>
                </SidebarMenuButton>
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
                <SidebarMenuButton render={<Link to="/servers" />}>
                  <Server />
                  <span>{t("Servers")}</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarMenuButton render={<Link to="/integrations" />}>
                  <Puzzle />
                  <span>{t("Integrations")}</span>
                </SidebarMenuButton>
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
                <SidebarMenuButton render={<Link to="/php" />}>
                  <PhpIcon />
                  <span>{t("PHP")}</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarMenuButton render={<Link to="/js" />}>
                  <JavaScriptIcon />
                  <span>{t("Node.js & Bun")}</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarMenuButton render={<Link to="/databases" />}>
                  <Database />
                  <span>{t("Databases")}</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarMenuButton render={<Link to="/caches" />}>
                  <Gauge />
                  <span>{t("Caches")}</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarMenuButton render={<Link to="/reverb" />}>
                  <AudioWaveform />
                  <span>{t("Reverb")}</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarMenuButton render={<Link to="/typesense" />}>
                  <Search />
                  <span>{t("Typesense")}</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarMenuButton render={<Link to="/garage" />}>
                  <HardDrive />
                  <span>{t("Garage")}</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarMenuButton render={<Link to="/mail" />}>
                  <Mail />
                  <span>{t("Mail")}</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
              <SidebarMenuItem>
                <SidebarMenuButton render={<Link to="/caddy" />}>
                  <CaddyIcon />
                  <span>{t("Caddy")}</span>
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
                <SidebarMenuButton render={<Link to="/settings" />}>
                  <Settings />
                  <span>{t("Settings")}</span>
                </SidebarMenuButton>
              </SidebarMenuItem>
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>
      </SidebarContent>
    </Sidebar>
  );
}
