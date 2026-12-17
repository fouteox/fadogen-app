import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import type { DeploymentSite, SiteDeployment } from "@/bindings";
import type { PreviewDeployment } from "@/lib/deployment-sites";

interface Props {
  site: DeploymentSite;
  observed?: SiteDeployment;
  /** The previews a preview environment runs. */
  previews?: readonly PreviewDeployment[];
  selected: boolean;
  removing: boolean;
  statusAvailable: boolean;
  pending: boolean;
  onSelect: () => void;
  onRollback: () => void;
  onRemove: () => void;
}

export function DeploymentSiteRow({
  site,
  observed,
  previews = [],
  selected,
  removing,
  statusAvailable,
  pending,
  onSelect,
  onRollback,
  onRemove,
}: Props) {
  const { t } = useTranslation();
  const preview = site.environment === "preview";
  return (
    <div
      role="group"
      aria-label={site.configuration.domain}
      className="flex flex-col items-start justify-between gap-3 rounded-md border p-3 @[46rem]:flex-row @[46rem]:items-center"
    >
      <div className="min-w-0 text-xs">
        <p className="font-medium">
          {site.configuration.id} · {preview ? t("Pull request previews") : t("Production")}
        </p>
        <p>
          {site.projectName} · {site.configuration.domain}
        </p>
        {site.configuration.tunneled && <p>{t("Through the server's tunnel")}</p>}
        {site.configuration.dns01 && (
          <p>
            DNS-01 · {site.configuration.dns01.provider} · {site.configuration.dns01.zone}
          </p>
        )}
        {preview && !removing && (
          <ul aria-label={t("Previews")} className="text-muted-foreground">
            {previews.map((entry) => (
              <li key={entry.id} className="break-all">
                #{entry.number} · {entry.domain} ·{" "}
                {entry.active === "removing" ? t("Removal is pending.") : entry.image}
              </li>
            ))}
          </ul>
        )}
        <p className="break-all text-muted-foreground">
          {removing
            ? t("Removal is pending. Retry to finish removing this site.")
            : preview
              ? statusAvailable
                ? previews.length === 0
                  ? t("No pull request is previewed.")
                  : null
                : t("Server status unavailable; the shared configuration is saved.")
              : observed?.image ||
                (statusAvailable
                  ? t("Not deployed yet.")
                  : t("Server status unavailable; the shared configuration is saved."))}
        </p>
      </div>
      <div className="flex max-w-full shrink-0 flex-wrap gap-2">
        <Button
          size="sm"
          variant="outline"
          disabled={pending || removing}
          onClick={onSelect}
          aria-pressed={selected}
        >
          {t("Select site")}
        </Button>
        {!preview && (
          <Button
            size="sm"
            variant="outline"
            disabled={pending || removing || !observed?.previousImage}
            onClick={onRollback}
            title={observed?.previousImage || undefined}
          >
            {t("Rollback")}
          </Button>
        )}
        <Button size="sm" variant="destructive" disabled={pending} onClick={onRemove}>
          {removing ? t("Retry removal") : t("Remove site")}
        </Button>
      </div>
    </div>
  );
}
