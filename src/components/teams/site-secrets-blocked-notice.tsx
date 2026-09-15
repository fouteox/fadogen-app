import { useTranslation } from "react-i18next";
import { KeyRound } from "lucide-react";
import type { Team } from "@/types";

type Site = Team["deploymentSites"][number];
type Reason = Team["blockedSiteSecrets"][number]["reason"];

interface SiteSecretsBlockedNoticeProps {
  team: Team;
}

/**
 * Lists the sites whose secret cannot be published again, grouped by why. After a member
 * removal or a declared incident, the secrets issued for a site are exposed and wait for an
 * integrity recovery the app does not offer yet, while concurrent issuances wait for a new
 * secret, which the app cannot issue yet either. It is kept apart from the credential
 * rotation notice.
 */
export function SiteSecretsBlockedNotice({ team }: SiteSecretsBlockedNoticeProps) {
  const { t } = useTranslation();
  const sitesBlockedBy = (reason: Reason) =>
    team.deploymentSites.filter((site) =>
      team.blockedSiteSecrets.some(
        (blocked) => blocked.siteId === site.id && blocked.reason === reason,
      ),
    );
  const exposed = sitesBlockedBy("recoveryRequired");
  const concurrent = sitesBlockedBy("concurrentIssuances");

  if (exposed.length === 0 && concurrent.length === 0) return null;

  return (
    <div
      className="border-warning/30 bg-warning/5 flex flex-col gap-4 rounded-lg border p-4"
      role="status"
    >
      <div className="flex items-center gap-3">
        <KeyRound className="text-warning size-5 shrink-0" />
        <h3 className="font-medium">{t("Site secrets need attention")}</h3>
      </div>
      {exposed.length > 0 && (
        <BlockedSites
          description={t(
            "A member removal or a declared incident exposed the secrets issued for these sites. Treat them as exposed: publishing a new secret stays blocked until integrity recovery is available.",
          )}
          sites={exposed}
        />
      )}
      {concurrent.length > 0 && (
        <BlockedSites
          description={t(
            "Two devices issued a secret for these sites at the same time. A new secret for each site would settle this, but the app cannot issue one yet.",
          )}
          sites={concurrent}
        />
      )}
    </div>
  );
}

function BlockedSites({ description, sites }: { description: string; sites: Site[] }) {
  return (
    <div className="flex flex-col gap-2">
      <p className="text-muted-foreground text-sm">{description}</p>
      <ul className="flex flex-col gap-2">
        {sites.map((site) => (
          <li
            key={site.id}
            className="bg-background flex min-w-0 flex-col rounded-md border px-3 py-2 text-sm"
          >
            <span className="truncate">{site.configuration.id}</span>
            <span className="text-muted-foreground truncate text-xs">
              {site.projectName} · {site.configuration.domain}
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}
