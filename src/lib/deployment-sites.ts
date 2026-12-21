import type { DeploymentEnvironment } from "@/bindings";
import type { DeploymentSite, Server, SiteDeployment, SiteRequest } from "@/types";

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

/** An explicit target must never silently resolve to its neighbour. */
export function selectedSite(sites: readonly DeploymentSite[], id?: string) {
  return id === undefined ? sites[0] : sites.find((site) => site.id === id);
}

export function siteServerLabel(server: Server) {
  return [server.name, server.ip].filter(Boolean).join(" · ");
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

/** The HTTP port a tunneled server reserves, which no site may hold. */
const TUNNEL_HTTP_PORT = 10080;
/** The longest prefix a preview adds to its environment's domain, `pr-999999.`. */
const PREVIEW_PREFIX_LENGTH = 10;
/** At most 50 previews of two ports each, as `SiteRequest::validate_preview` allows. */
const MAX_PREVIEW_PORTS = 100;

// Mirror SiteRequest::validate and validate_preview, including the HTTP port
// reserved for the tunnel.
export function siteErrors(
  site: SiteRequest,
  serverId: string,
  sites: readonly DeploymentSite[],
  environment: DeploymentEnvironment = "production",
): SiteErrors {
  const taken = deploymentSitesForServer(serverId, sites).map(({ site }) => site);
  const targets = taken.map(({ configuration }) => configuration);
  const preview = environment === "preview";
  const errors: SiteErrors = {};
  if (
    site.domain.length > (preview ? 253 - PREVIEW_PREFIX_LENGTH : 253) ||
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
  const ports = heldPorts(taken);
  if (preview) {
    for (const field of ["bluePort", "greenPort"] as const)
      if (!validPort(site[field], 1024)) errors[field] = "invalid";
    if (errors.bluePort || errors.greenPort) return errors;
    const held = range(site.bluePort, site.greenPort);
    if (held.length < 2 || held.length > MAX_PREVIEW_PORTS || held.includes(TUNNEL_HTTP_PORT))
      errors.greenPort = "invalid";
    else if (held.some((port) => ports.has(port)))
      errors[ports.has(site.greenPort) ? "greenPort" : "bluePort"] = "taken";
    return errors;
  }
  for (const field of ["bluePort", "greenPort"] as const) {
    if (!validPort(site[field], 1024) || site[field] === TUNNEL_HTTP_PORT)
      errors[field] = "invalid";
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
