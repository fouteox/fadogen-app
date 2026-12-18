import type { DeploymentSite, Server, SiteDeployment } from "@/bindings";

/** A pull request's preview, as the server reports it. */
export type PreviewDeployment = SiteDeployment & { number: number };

/**
 * The previews a preview environment runs: the server names each
 * `<site>-pr-<number>`, ordered here by pull request.
 */
export function previewsOf(siteId: string, runtime: readonly SiteDeployment[]) {
  const prefix = `${siteId}-pr-`;
  return runtime
    .filter(
      (entry) =>
        entry.id.startsWith(prefix) && /^[1-9][0-9]{0,5}$/.test(entry.id.slice(prefix.length)),
    )
    .map((entry) => ({ ...entry, number: Number(entry.id.slice(prefix.length)) }))
    .sort((a, b) => a.number - b.number);
}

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
      const previews: PreviewDeployment[] =
        site.environment === "preview" ? previewsOf(site.id, runtime) : [];
      return {
        site,
        observed,
        previews,
        removing: site.removalRequested || observed?.active === "removing",
      };
    });
}

/** A project's production sites. Preview environments are managed from their server. */
export function projectSites(projectId: string, sites: readonly DeploymentSite[] = []) {
  return sites.filter(
    (site) =>
      !site.removed &&
      site.environment !== "preview" &&
      site.configuration.projectId === projectId,
  );
}

/** Propose unused labels and port pairs even while another site is being removed. */
export function siteDefaults(name: string, serverId: string, sites: readonly DeploymentSite[]) {
  const taken = deploymentSitesForServer(serverId, sites).map(({ site }) => site);
  const names = new Set(taken.map(({ configuration }) => configuration.id));
  // A preview environment holds every port of its range.
  const ports = new Set(
    taken.flatMap(({ environment, configuration: { bluePort, greenPort } }) =>
      environment === "preview"
        ? Array.from({ length: greenPort - bluePort + 1 }, (_, i) => bluePort + i)
        : [bluePort, greenPort],
    ),
  );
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
