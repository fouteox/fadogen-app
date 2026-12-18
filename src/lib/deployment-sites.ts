import type { DeploymentSite, Server, SiteDeployment, SiteRequest } from "@/bindings";

export function deploymentSitesForServer(
  serverId: string,
  sites: readonly DeploymentSite[] = [],
  runtime: readonly SiteDeployment[] = [],
) {
  const observations = new Map(runtime.map((entry) => [entry.id, entry]));
  return sites
    .filter((site) => site.serverId === serverId && !site.removed)
    .map((site) => {
      const observed = observations.get(site.id);
      return { site, observed, removing: site.removalRequested || observed?.active === "removing" };
    });
}

export function projectSites(projectId: string, sites: readonly DeploymentSite[] = []) {
  return sites.filter((site) => !site.removed && site.configuration.projectId === projectId);
}

/** An explicit target must never silently resolve to its neighbour. */
export function selectedSite(sites: readonly DeploymentSite[], id?: string) {
  return id === undefined ? sites[0] : sites.find((site) => site.id === id);
}

export function siteServerLabel(server: Server) {
  return [server.name, server.ip].filter(Boolean).join(" · ");
}

/** Propose unused labels and port pairs even while another site is being removed. */
export function siteDefaults(name: string, serverId: string, sites: readonly DeploymentSite[]) {
  const targets = deploymentSitesForServer(serverId, sites).map(({ site }) => site.configuration);
  const names = new Set(targets.map(({ id }) => id));
  const ports = new Set(targets.flatMap(({ bluePort, greenPort }) => [bluePort, greenPort]));
  const base =
    name
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .slice(0, 48)
      .replace(/^-|-$/g, "") || "site";
  let id = base;
  for (let i = 2; names.has(id); i++) {
    const suffix = "-" + i;
    id = base.slice(0, 48 - suffix.length) + suffix;
  }
  let port = 18080;
  while (ports.has(port) || ports.has(port + 1)) port += 2;
  return { id, bluePort: port, greenPort: port + 1 };
}

export function siteConflict(
  site: SiteRequest,
  serverId: string,
  sites: readonly DeploymentSite[],
) {
  const targets = deploymentSitesForServer(serverId, sites).map(({ site }) => site.configuration);
  if (targets.some(({ domain }) => domain === site.domain)) return "domain";
  if (targets.some(({ id }) => id === site.id)) return "id";
  const ports = new Set(targets.flatMap(({ bluePort, greenPort }) => [bluePort, greenPort]));
  if (ports.has(site.bluePort)) return "bluePort";
  if (ports.has(site.greenPort) || site.bluePort === site.greenPort) return "greenPort";
}

export function productionState(
  removing: boolean,
  status: "pending" | "error" | "success",
  observed?: SiteDeployment,
) {
  if (removing) return "removing";
  if (status !== "success") return status;
  return observed?.image ? "deployed" : "linked";
}

/** A tunnel is not usable until Cloudflare returns an id. */
export function availableSiteServers(servers: readonly Server[]) {
  return servers.filter(
    (server) =>
      server.managedUsername === "deploy" &&
      server.status === "ready" &&
      (!server.tunnel || server.tunnel.tunnelId),
  );
}
