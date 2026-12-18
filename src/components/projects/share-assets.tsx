import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useLocalViteAssets } from "@/hooks/queries/use-tunnels";
import { getErrorMessage } from "@/lib/utils";

export function ShareAssets({
  id,
  canStart,
  onStart,
}: {
  id: string;
  canStart: boolean;
  onStart: (build: boolean) => void;
}) {
  const { t } = useTranslation();
  const assets = useLocalViteAssets(id);
  return (
    <div className="space-y-3 text-sm">
      {assets.data && (
        <p className="text-muted-foreground">
          {t(
            "Visitors cannot reach your local Vite server. Fadogen will build the assets, pause Vite and resume it when sharing stops.",
          )}
        </p>
      )}
      {assets.error ? (
        <div role="alert">
          <p className="text-destructive">{getErrorMessage(assets.error, t("Operation failed"))}</p>
          <Button size="sm" variant="outline" onClick={() => void assets.refetch()}>
            {t("Retry")}
          </Button>
        </div>
      ) : (
        <div className="flex justify-end">
          <Button
            size="sm"
            disabled={!canStart || assets.isPending}
            onClick={() => onStart(!!assets.data)}
          >
            {assets.data ? t("Build assets and share") : t("Share")}
          </Button>
        </div>
      )}
    </div>
  );
}
