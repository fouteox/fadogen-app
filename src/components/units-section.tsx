import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2, RefreshCw, Terminal } from "lucide-react";
import { Button } from "@/components/ui/button";
import { GlassIconButton } from "@/components/glass-icon-button";
import { StatusIndicator } from "@/components/status-indicator";
import { UnitLogsViewer, unitDisplayName } from "@/components/unit-logs-viewer";
import { catalogUnits, toggleOpenService, unitTone } from "@/lib/units";
import { cn } from "@/lib/utils";
import type { UnitStatus } from "@/types";

/**
 * Fadogen's own Units as systemd sees them in the Machine — the static
 * catalog, which belongs to no project — with their journal on demand (this
 * is where the Traefik logs used to live). A project's pod and members are
 * shown on that project's page, where the developer decides about them
 * (issue #139).
 */
export function UnitsSection({
  units,
  onReconcile,
  isReconciling,
}: {
  units: UnitStatus[] | null;
  onReconcile: () => void;
  isReconciling: boolean;
}) {
  const { t } = useTranslation();
  const [openLogsService, setOpenLogsService] = useState<string | null>(null);
  const catalog = catalogUnits(units);
  // The journal stays open only while its Unit is still observed: a Machine
  // that stops takes the cards away, and a panel left behind would keep
  // polling a journal nothing can read.
  const openUnit = catalog.find((unit) => unit.name === openLogsService) ?? null;

  return (
    <div className="space-y-3">
      <div className="flex items-center justify-between gap-2">
        <h2 className="text-sm font-medium text-muted-foreground">{t("Units")}</h2>
        {/* Replays the launch reconciliation and consumes the durable
            Machine tokens on success: the retry the banner asks for
            (ADR 0025). */}
        <Button variant="outline" size="sm" onClick={onReconcile} disabled={isReconciling}>
          {isReconciling ? (
            <Loader2 className="size-3.5 animate-spin" />
          ) : (
            <RefreshCw className="size-3.5" />
          )}
          {t("Reconcile the containers")}
        </Button>
      </div>
      <div className="grid gap-3 grid-cols-1 sm:grid-cols-2 lg:grid-cols-3">
        {catalog.map((unit) => (
          <div
            key={unit.name}
            className="flex items-center gap-3 rounded-lg border border-border p-3"
          >
            {/* Nothing switches the catalog off, so an inactive Unit here
                is a failure — the tone still reads the desired state, the
                one thing that tells the two apart. */}
            <StatusIndicator tone={unitTone(unit)} />
            <div className="flex-1 min-w-0">
              <div className="font-medium text-sm">{unitDisplayName(unit.name)}</div>
              <div className="text-xs text-muted-foreground">
                {unit.active ? t("Active") : t("Inactive")}
              </div>
            </div>
            <GlassIconButton
              onClick={() => setOpenLogsService((open) => toggleOpenService(open, unit.name))}
              title={t("Logs")}
              className={cn("size-7", openLogsService === unit.name && "bg-accent")}
            >
              <Terminal className="size-4" />
            </GlassIconButton>
          </div>
        ))}
      </div>
      {openUnit !== null && <UnitLogsViewer service={openUnit.name} />}
    </div>
  );
}
