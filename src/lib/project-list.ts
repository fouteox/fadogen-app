import { membersOwedTheirData } from "./copy-due";
import { isServedByPhp } from "./project-server";
import type {
  NativeOctaneState,
  ProjectPodState,
  ProjectListEntry_Serialize,
  Status,
} from "@/bindings";
import type { DeploymentSite, PhpVersion, Project, ProjectActivity, UnitStatus } from "@/types";
import { projectSites } from "@/lib/deployment-sites";
import { isApplicationUnit, projectUnitPanel, unitTone } from "@/lib/units";

// Keep the choice on the list's history entry so Back can restore a revealed folder.
export function projectListSearch(search: Record<string, unknown>): { folders?: boolean } {
  return search.folders === true ? { folders: true } : {};
}

export function isUnrecognizedFolder(
  entry: ProjectListEntry_Serialize,
  sites?: readonly DeploymentSite[],
) {
  // A deployment link is also an explicit project choice, including previews.
  return !!entry.unrecognized && projectSites(entry.id, sites).length === 0;
}

export function visibleProjects(
  entries: readonly ProjectListEntry_Serialize[],
  showFolders: boolean,
  sites?: readonly DeploymentSite[],
) {
  const detected = entries.filter((entry) => !isUnrecognizedFolder(entry, sites));
  return {
    projects: showFolders ? entries : detected,
    folderCount: entries.length - detected.length,
  };
}

export interface ProjectLinks {
  state: "unknown" | "none" | "linked" | "removing";
  domains: string[];
  pendingDomains?: string[];
}

// Reading the list never initiates SSH connections. A link does not prove a site is live.
export function projectLinks(projectId: string, sites?: readonly DeploymentSite[]): ProjectLinks {
  if (!sites) return { state: "unknown", domains: [] };
  // A preview environment's domain only names its previews' parent.
  const links = projectSites(projectId, sites).filter((site) => site.environment !== "preview");
  if (!links.length) return { state: "none", domains: [] };
  const domains = links.map((site) => site.configuration.domain);
  const pendingDomains = links
    .filter((site) => site.removalRequested)
    .map((site) => site.configuration.domain);
  return pendingDomains.length
    ? { state: "removing", domains, pendingDomains }
    : { state: "linked", domains };
}

export type RowState = "stopped" | "running" | "starting" | "failed" | "unknown" | "served";

export function processRowState(activity: Status | undefined, available: boolean): RowState {
  if (!available) return "unknown";
  switch (activity?.state) {
    case "starting":
    case "running":
      return activity.state;
    case "exited":
      return "failed";
    default:
      return "stopped";
  }
}

export function phpRowState(project: Project, versions?: PhpVersion[]): RowState {
  const php = versions?.find((item) =>
    project.php_version === "default" ? item.is_default : item.version === project.php_version,
  );
  if (!php) return "unknown";
  return php.fpm_status === "running" ? "served" : "stopped";
}

export function podRowState(
  units: UnitStatus[] | null,
  identity?: string,
  applicationReady?: boolean | null,
): RowState {
  const { pod, members } = projectUnitPanel(units, identity ?? null, null);
  if (!pod) return "unknown";
  if (!pod.active) return unitTone(pod) === "failed" ? "failed" : "stopped";
  const app = members.find(isApplicationUnit);
  if (!app) return "unknown";
  if (!app.unit.active) return "failed";
  return applicationReady === false ? "starting" : "running";
}

// Only the process behind this project's local domain can make its Open action available.
export function serverActivity(project: Project, activity?: ProjectActivity): Status | undefined {
  if (project.mode === "container" || isServedByPhp(project)) return undefined;
  // Match native_upstream, including Go or Rust projects with a manual override.
  return project.manual_port !== null
    ? activity?.ports[project.manual_port]
    : (activity?.compiled ?? undefined);
}

export function octaneRowState(data?: NativeOctaneState): RowState {
  if (!data || data.state === "off") return "unknown";
  return data.state === "exited" ? "failed" : data.state;
}

export function canStartPod(recorded?: ProjectPodState | null) {
  return (
    !!recorded &&
    !recorded.switchedOn &&
    !membersOwedTheirData("container", recorded.copyDue).length
  );
}

export function rowActions(state: RowState, pending: boolean, canStart: boolean, canStop: boolean) {
  const active = state === "running" || state === "starting";
  const ready = state === "running" || state === "served";
  const primary =
    ready || state === "starting" ? "open" : canStart && state !== "unknown" ? "start" : "details";
  return {
    displayState: pending && state === "stopped" ? "preparing" : state,
    primary,
    stop: active && canStop,
    openDisabled: !ready || pending,
  } as const;
}
