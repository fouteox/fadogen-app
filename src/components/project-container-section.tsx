import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2, Terminal } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { Tooltip, TooltipTrigger, TooltipContent } from "@/components/ui/tooltip";
import { UnitLogsViewer } from "@/components/unit-logs-viewer";
import { useProjectContainerState } from "@/hooks/queries/use-mode";
import { usePolledModeStatus } from "@/hooks/queries/use-mode";
import { useSetProjectOctane } from "@/hooks/queries/use-projects";
import { projectUnitPanel, toggleOpenService, unitRoleLabel, unitTone } from "@/lib/units";
import { cn, getErrorMessage } from "@/lib/utils";
import { DEV_MODE, type DevMode, type UnitStatus } from "@/types";

/**
 * The project's container switch and the Units it has deposited, shown in
 * Container mode only: its pod, and the members the pod's service drives.
 * Switched on means the deposited pod file carries its [Install] section, so
 * systemd brings the pod back at every Machine boot (ADR 0017); the observed
 * states come from the polled mode status, and every journal is one click
 * away (issue #139).
 */
export function ProjectContainerSection({
  projectId,
  mode,
  octane,
}: {
  projectId: string;
  mode: DevMode;
  octane: boolean;
}) {
  const { t } = useTranslation();
  // Polled: no event fires when the pod dies or restarts, only the poll
  // keeps these indicators honest while the page stays open.
  const modeStatus = usePolledModeStatus();
  const { stateQuery, mutation } = useProjectContainerState(projectId);
  const octaneMutation = useSetProjectOctane();
  const [openLogsService, setOpenLogsService] = useState<string | null>(null);

  // The pod belongs to a container project alone (ADR 0025).
  if (mode !== DEV_MODE.CONTAINER) return null;

  const recorded = stateQuery.data ?? null;
  const { pod, members, openUnit } = projectUnitPanel(
    modeStatus?.units ?? null,
    recorded?.identity ?? null,
    openLogsService,
  );
  // An unreadable reference copy is an error, never "switched off": the
  // control is disabled and the failure shown instead of a false OFF.
  const switchedOn = recorded?.switchedOn ?? false;
  const stateError = stateQuery.isError
    ? getErrorMessage(stateQuery.error, t("The switch state could not be read"))
    : null;
  const toggleLogs = (service: string) =>
    setOpenLogsService((open) => toggleOpenService(open, service));

  const handleSwitch = (checked: boolean) => {
    mutation.mutate(checked, {
      onSuccess: () =>
        toast.success(checked ? t("Project switched on") : t("Project switched off")),
      onError: (error) => toast.error(getErrorMessage(error, t("Failed to switch the project"))),
    });
  };

  const handleOctane = (checked: boolean) => {
    octaneMutation.mutate(
      { id: projectId, octane: checked },
      {
        onSuccess: () => toast.success(checked ? t("Octane enabled") : t("Octane disabled")),
        onError: (error) => toast.error(getErrorMessage(error, t("Failed to update Octane"))),
      },
    );
  };

  return (
    <div>
      <h2 className="mb-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">
        {t("Container")}
      </h2>
      <div className="divide-y divide-border">
        <div className="flex items-center justify-between py-3.5">
          <div className="flex items-center gap-2 min-w-0">
            <span className="text-sm">{t("Pod")}</span>
            <UnitState unit={pod} />
          </div>
          <div className="flex items-center gap-1">
            <UnitLogsButton unit={pod} openService={openLogsService} onToggle={toggleLogs} />
            {mutation.isPending && <Loader2 className="size-3 animate-spin" />}
            <Switch
              size="sm"
              checked={switchedOn}
              disabled={mutation.isPending || stateQuery.isPending || stateQuery.isError}
              onCheckedChange={handleSwitch}
            />
          </div>
        </div>
        {/* The members the pod's service drives: PHP, and the database and
            cache the project's `.env` asked for (ADR 0013). */}
        {members.map(({ unit, role }) => (
          <div key={unit.name} className="flex items-center justify-between py-3.5">
            <div className="flex items-center gap-2 min-w-0">
              <span className="truncate text-sm">{unitRoleLabel(t, role)}</span>
              <UnitState unit={unit} />
            </div>
            <UnitLogsButton unit={unit} openService={openLogsService} onToggle={toggleLogs} />
          </div>
        ))}
        <div className="flex items-center justify-between py-3.5">
          <div className="min-w-0">
            <span className="text-sm">{t("Laravel Octane")}</span>
            <p className="text-xs text-muted-foreground">
              {t("Runs the pod on octane:start; saves reload the workers")}
            </p>
          </div>
          <div className="flex items-center gap-1">
            {octaneMutation.isPending && <Loader2 className="size-3 animate-spin" />}
            <Switch
              size="sm"
              checked={octane}
              disabled={octaneMutation.isPending}
              onCheckedChange={handleOctane}
            />
          </div>
        </div>
        {stateError && (
          <div className="py-3.5">
            <p className="text-xs text-destructive">{stateError}</p>
          </div>
        )}
        {openUnit !== null && (
          <div className="py-3.5">
            <UnitLogsViewer service={openUnit.name} />
          </div>
        )}
      </div>
    </div>
  );
}

/**
 * Observed state of one of a project's Units, or nothing while the Machine
 * observes none.
 */
function UnitState({ unit }: { unit: UnitStatus | null }) {
  const { t } = useTranslation();
  if (unit === null) return null;
  const tone = unitTone(unit);

  return (
    <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
      <span
        className={cn(
          "size-2 rounded-full",
          tone === "active"
            ? "bg-success animate-pulse-indicator"
            : tone === "failed"
              ? "bg-destructive"
              : "bg-muted-foreground/50",
        )}
      />
      {unit.active ? t("Active") : t("Inactive")}
    </span>
  );
}

/** Opens the journal of one observed Unit, one panel at a time. */
function UnitLogsButton({
  unit,
  openService,
  onToggle,
}: {
  unit: UnitStatus | null;
  openService: string | null;
  onToggle: (service: string) => void;
}) {
  const { t } = useTranslation();

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            variant="ghost"
            size="icon-xs"
            // The tooltip is not a name: an icon-only button needs its own,
            // or nothing reading by name — a screen reader, a test — can
            // tell these rows apart.
            aria-label={t("Logs")}
            className={cn(unit !== null && openService === unit.name && "bg-accent")}
            disabled={unit === null}
            onClick={() => unit !== null && onToggle(unit.name)}
          >
            <Terminal className="size-3" />
          </Button>
        }
      />
      <TooltipContent>{t("Logs")}</TooltipContent>
    </Tooltip>
  );
}
