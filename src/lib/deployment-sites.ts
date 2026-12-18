import type {
  DeploymentEnvironment,
  DeploymentSite,
  Server,
  SiteDeployment,
  SiteRequest,
} from "@/bindings";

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

/** A project's sites, its preview environments included. */
export function projectSites(projectId: string, sites: readonly DeploymentSite[] = []) {
  return sites.filter((site) => !site.removed && site.configuration.projectId === projectId);
}

/** The ports a preview environment reserves for its previews. */
export const PREVIEW_RANGE = 20;

/** Propose an unused label and unused ports even while another site is being removed. */
export function siteDefaults(
  name: string,
  serverId: string,
  sites: readonly DeploymentSite[],
  environment: DeploymentEnvironment = "production",
) {
  const taken = deploymentSitesForServer(serverId, sites).map(({ site }) => site);
  const names = new Set(taken.map(({ configuration }) => configuration.id));
  const ports = heldPorts(taken);
  const preview = environment === "preview";
  const base =
    (
      name
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, "-")
        .replace(/^-|-$/g, "") || "site"
    )
      .slice(0, preview ? 39 : 48)
      .replace(/-$/, "") + (preview ? "-previews" : "");
  let id = base;
  for (let i = 2; names.has(id); i++) {
    const suffix = "-" + i;
    id = base.slice(0, 48 - suffix.length) + suffix;
  }
  const span = preview ? PREVIEW_RANGE : 2;
  const free = (first: number) =>
    Array.from({ length: span }, (_, i) => first + i).every((port) => !ports.has(port));
  let port = preview ? 19000 : 18080;
  while (!free(port)) port += span;
  return { id, bluePort: port, greenPort: port + span - 1 };
}

/** The ports a server's sites hold: a preview environment holds every port of its range. */
function heldPorts(sites: readonly DeploymentSite[]) {
  return new Set(
    sites.flatMap(({ environment, configuration: { bluePort, greenPort } }) =>
      environment === "preview" ? range(bluePort, greenPort) : [bluePort, greenPort],
    ),
  );
}

function range(first: number, last: number) {
  return Array.from({ length: Math.max(0, last - first + 1) }, (_, i) => first + i);
}

/** The first field of a site that collides with another site of its server, if any. */
export function siteConflict(
  site: SiteRequest,
  serverId: string,
  sites: readonly DeploymentSite[],
  environment: DeploymentEnvironment = "production",
) {
  const taken = deploymentSitesForServer(serverId, sites).map(({ site }) => site);
  if (taken.some(({ configuration: { domain } }) => domain === site.domain)) return "domain";
  if (taken.some(({ configuration: { id } }) => id === site.id)) return "id";
  const ports = heldPorts(taken);
  if (environment === "preview") {
    if (site.greenPort <= site.bluePort) return "greenPort";
    const held = range(site.bluePort, site.greenPort).find((port) => ports.has(port));
    if (held === undefined) return undefined;
    return held === site.greenPort ? "greenPort" : "bluePort";
  }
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
