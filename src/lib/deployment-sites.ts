import type { DeploymentSite, SiteDeployment } from "@/bindings";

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
