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

type SiteField =
  | "domain"
  | "repository"
  | "id"
  | "healthPath"
  | "containerPort"
  | "bluePort"
  | "greenPort";
export type SiteErrors = Partial<Record<SiteField, "invalid" | "taken" | "duplicate">>;

function validLabel(value: string) {
  return value.length <= 63 && /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(value);
}

function validPort(value: number, min: number) {
  return Number.isInteger(value) && value >= min && value <= 65535;
}

// Mirror SiteRequest::validate, including the HTTP port reserved for the tunnel.
export function siteErrors(
  site: SiteRequest,
  serverId: string,
  sites: readonly DeploymentSite[],
): SiteErrors {
  const targets = deploymentSitesForServer(serverId, sites).map(({ site }) => site.configuration);
  const errors: SiteErrors = {};
  if (
    site.domain.length > 253 ||
    !site.domain.includes(".") ||
    !site.domain.split(".").every(validLabel)
  )
    errors.domain = "invalid";
  else if (targets.some(({ domain }) => domain === site.domain)) errors.domain = "taken";
  if (!/^ghcr\.io\/[a-z0-9_.-]+\/[a-z0-9_.-]+$/.test(site.repository))
    errors.repository = "invalid";
  if (site.id.length > 48 || !validLabel(site.id)) errors.id = "invalid";
  else if (targets.some(({ id }) => id === site.id)) errors.id = "taken";
  if (site.healthPath.length > 1024 || !/^\/(?!\/)[a-zA-Z0-9_~./-]*$/.test(site.healthPath))
    errors.healthPath = "invalid";
  if (!validPort(site.containerPort, 1)) errors.containerPort = "invalid";
  const ports = new Set(targets.flatMap(({ bluePort, greenPort }) => [bluePort, greenPort]));
  for (const field of ["bluePort", "greenPort"] as const) {
    if (!validPort(site[field], 1024) || site[field] === 10080) errors[field] = "invalid";
    else if (ports.has(site[field])) errors[field] = "taken";
    else if (site.bluePort === site.greenPort) errors[field] = "duplicate";
  }
  return errors;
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
