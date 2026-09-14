import { useTranslation } from "react-i18next";
import { KeyRound } from "lucide-react";
import type { Team } from "@/types";

interface SiteSecretsBlockedNoticeProps {
  team: Team;
}

/**
 * Lists the sites whose secret cannot be published again. A member removal or a declared
 * incident waits for an integrity recovery the app does not offer yet, and concurrent
 * issuances wait for a new secret, so the notice stays until the backend lifts the block.
 * It is kept apart from the credential rotation notice, which marking the rotation complete
 * clears.
 */
export function SiteSecretsBlockedNotice({ team }: SiteSecretsBlockedNoticeProps) {
  const { t } = useTranslation();
  const blocked = team.deploymentSites.filter((site) => team.blockedSiteSecrets.includes(site.id));

  if (blocked.length === 0) return null;

  return (
    <div className="border-warning/30 bg-warning/5 flex flex-col gap-3 rounded-lg border p-4">
      <div className="flex items-start gap-3" role="status">
        <KeyRound className="text-warning mt-0.5 size-5 shrink-0" />
        <div className="flex flex-col gap-1">
          <h3 className="font-medium">{t("Site secrets blocked")}</h3>
          <p className="text-muted-foreground text-sm">
            {t(
              "A member removal, a declared incident or secrets issued at the same time on two devices prevent publishing a new secret for these sites. Their current secrets stay in place.",
            )}
          </p>
        </div>
      </div>
      <ul className="flex flex-col gap-2">
        {blocked.map((site) => (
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
