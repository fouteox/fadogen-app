import { useTranslation } from "react-i18next";
import type { UseQueryResult } from "@tanstack/react-query";
import type { Team } from "@/bindings";
import { getErrorMessage } from "@/lib/utils";
import { Button } from "@/components/ui/button";

export function TeamPermissionsError({ team }: { team: UseQueryResult<Team | null> }) {
  const { t } = useTranslation();
  if (!team.isError) return null;
  return (
    <div className="mb-3 flex items-center justify-between gap-4 rounded-lg border border-warning/50 bg-warning/5 p-3 text-sm">
      <div role="alert" className="min-w-0 [overflow-wrap:anywhere]">
        <p className="font-medium">{t("Team permissions unavailable. Changes are paused.")}</p>
        <p className="text-muted-foreground">
          {getErrorMessage(team.error, t("Operation failed"))}
        </p>
      </div>
      <Button
        size="sm"
        variant="outline"
        disabled={team.isFetching}
        onClick={() => void team.refetch()}
      >
        {t("Try again")}
      </Button>
    </div>
  );
}
