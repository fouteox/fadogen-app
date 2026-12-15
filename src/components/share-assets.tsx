import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useLocalViteAssets, useStartTunnel } from "@/hooks/queries/use-tunnels";
import { getErrorMessage } from "@/lib/utils";

export function ShareAssets({ id, canStart }: { id: string; canStart: boolean }) {
  const { t } = useTranslation();
  const assets = useLocalViteAssets(id);
  const build = useStartTunnel(true);
  const failure = assets.error ?? build.error;
  if (!assets.data && !failure && !build.isPending) return null;
  return (
    <aside className="space-y-2 py-3 text-sm">
      {assets.data && (
        <p>
          {t(
            "Visitors cannot reach your local Vite server. Build the scripts and styles before sharing. Fadogen pauses its own Vite server during the share. Stop any external Vite server yourself.",
          )}
        </p>
      )}
      {assets.data && canStart && (
        <Button
          size="sm"
          variant="outline"
          disabled={build.isPending}
          onClick={() => build.mutate(id)}
        >
          {t("Build assets and share")}
        </Button>
      )}
      {build.isPending && <p role="status">{t("Preparing assets for sharing…")}</p>}
      {failure && (
        <p role="alert" className="text-destructive">
          {getErrorMessage(failure, t("An error occurred. Please try again."))}
        </p>
      )}
    </aside>
  );
}
