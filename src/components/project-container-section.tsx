import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2, Terminal } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { Tooltip, TooltipTrigger, TooltipContent } from "@/components/ui/tooltip";
import { UnitLogsViewer } from "@/components/unit-logs-viewer";
import {
  usePolledModeStatus,
  useProjectContainerState,
  type PodGesture,
} from "@/hooks/queries/use-mode";
import { StatusIndicator } from "@/components/status-indicator";
import { membersOwedTheirData } from "@/lib/copy-due";
import {
  memberTone,
  projectUnitPanel,
  toggleOpenService,
  unitRoleLabel,
  unitTone,
  type UnitTone,
} from "@/lib/units";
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
export function ProjectContainerSection({ projectId, mode }: { projectId: string; mode: DevMode }) {
  const { t } = useTranslation();
  // Polled: no event fires when the pod dies or restarts, only the poll
  // keeps these indicators honest while the page stays open.
  const modeStatus = usePolledModeStatus();
  const { stateQuery, mutation, busy } = useProjectContainerState(projectId);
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
  // An entry that failed before the copy leaves these members empty in the
  // pod while the native side still holds their data (ADR 0025).
  const owed = membersOwedTheirData(mode, recorded?.copyDue ?? null);
  const toggleLogs = (service: string) =>
    setOpenLogsService((open) => toggleOpenService(open, service));

  const ask = (gesture: PodGesture, done: string) =>
    mutation.mutate(gesture, {
      onSuccess: () => toast.success(done),
      onError: (error) => toast.error(getErrorMessage(error, t("Failed to switch the project"))),
    });
  const switchOn = () => ask("switchOn", t("Project switched on"));

  return (
    <div>
      <h2 className="border-b pb-2 text-sm font-semibold">{t("Container")}</h2>
      <div className="divide-y divide-border">
        <div className="flex items-center justify-between py-2.5">
          <div className="flex items-center gap-2 min-w-0">
            <span className="text-sm">{t("Pod")}</span>
            {pod !== null && <UnitState unit={pod} tone={unitTone(pod)} />}
          </div>
          <div className="flex items-center gap-1">
            <UnitLogsButton
              label={t("Pod")}
              unit={pod}
              openService={openLogsService}
              onToggle={toggleLogs}
            />
            {busy && <Loader2 className="size-3 animate-spin" />}
            <Switch
              aria-label={t("Pod")}
              size="sm"
              checked={switchedOn}
              disabled={busy || stateQuery.isPending || stateQuery.isError}
              onCheckedChange={(checked) =>
                checked ? switchOn() : ask("switchOff", t("Project switched off"))
              }
            />
          </div>
        </div>
        {/* The members the pod's service drives: the app, and the database and
            cache the project's `.env` asked for (ADR 0013). */}
        {members.map(({ unit, role }) => (
          <div key={unit.name} className="flex items-center justify-between py-2.5">
            <div className="flex items-center gap-2 min-w-0">
              <span className="truncate text-sm">{unitRoleLabel(t, role)}</span>
              <UnitState unit={unit} tone={memberTone(unit, pod)} />
            </div>
            <UnitLogsButton
              label={unitRoleLabel(t, role)}
              unit={unit}
              openService={openLogsService}
              onToggle={toggleLogs}
            />
          </div>
        ))}
        {recorded?.applicationReady != null && switchedOn && (
          <div className="flex items-center justify-between gap-3 py-3.5">
            <p role="status" className="text-xs text-muted-foreground">
              {recorded.applicationReady
                ? t("The application server is listening.")
                : t(
                    "Waiting for the application server. Check the build logs if it does not start.",
                  )}
            </p>
            <Button
              size="sm"
              variant="outline"
              disabled={busy || stateQuery.isError}
              onClick={switchOn}
            >
              {t("Rebuild and restart")}
            </Button>
          </div>
        )}
        {owed.length > 0 && (
          <div className="flex items-center justify-between gap-3 py-2.5">
            <p className="text-xs text-destructive">
              {t(
                "Not copied into the pod yet: {{members}}. The native side still holds this data, and coming back to the Native mode now leaves it as it is. Copying replaces what the pod wrote since, and Fadogen keeps a backup of it.",
                { members: owed.map((role) => unitRoleLabel(t, role)).join(", ") },
              )}
            </p>
            {/* Which side holds the data the project goes on with is the
                developer's to say: both may have been written since. */}
            <div className="flex shrink-0 items-center gap-1">
              <Button
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => ask("copy", t("Data copied into the pod"))}
              >
                {t("Copy now")}
              </Button>
              <Button
                variant="ghost"
                size="sm"
                disabled={busy}
                onClick={() => ask("keep", t("The pod keeps its own data"))}
              >
                {t("Keep the pod's data")}
              </Button>
            </div>
          </div>
        )}
        {/* Fadogen loads the dump into an empty database at each gesture
            that switches the pod on; the PHP member has no database client
            to reload it itself (issue #153). */}
        {recorded?.carriesSchemaDump && (
          <div className="py-2.5">
            <p className="text-xs text-muted-foreground">
              {t(
                "migrate:fresh, or db:wipe then migrate, cannot reload the schema dump from the PHP container. Run db:wipe, switch the pod off and on again so Fadogen loads it into the empty database, then run migrate. Or delete database/schema/.",
              )}
            </p>
          </div>
        )}
        {stateError && (
          <div className="py-2.5">
            <p className="text-xs text-destructive">{stateError}</p>
          </div>
        )}
        {openUnit !== null && (
          <div className="py-2.5">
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
function UnitState({ unit, tone }: { unit: UnitStatus | null; tone: UnitTone }) {
  const { t } = useTranslation();
  if (unit === null) return null;

  return (
    <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
      <StatusIndicator tone={tone} className="size-2" />
      {tone === "failed" ? t("Failed") : unit.active ? t("Active") : t("Inactive")}
    </span>
  );
}

/** Opens the journal of one observed Unit, one panel at a time. */
function UnitLogsButton({
  label,
  unit,
  openService,
  onToggle,
}: {
  label: string;
  unit: UnitStatus | null;
  openService: string | null;
  onToggle: (service: string) => void;
}) {
  const { t } = useTranslation();

  const logs = t("{{unit}} Logs", { unit: label });
  const expanded = unit !== null && openService === unit.name;
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            variant="ghost"
            size="icon-xs"
            aria-label={logs}
            aria-expanded={expanded}
            className={cn(expanded && "bg-accent")}
            disabled={unit === null}
            onClick={() => unit !== null && onToggle(unit.name)}
          >
            <Terminal className="size-3" />
          </Button>
        }
      />
      <TooltipContent>{logs}</TooltipContent>
    </Tooltip>
  );
}
