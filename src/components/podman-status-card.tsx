import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import { StatusIndicator } from "@/components/status-indicator";
import { useMachinePhase, useModeStatus } from "@/hooks/queries/use-mode";
import {
  containerModeCommand,
  containerModeNextStep,
  containerModeUnavailableReason,
  hostWarningNotice,
  isTransientMachineState,
  machineStateLabel,
  shownMachineState,
} from "@/lib/podman";

/**
 * Engine card: whether Podman makes the Container mode available, and when it
 * does not, why and what the developer can do about it. Fadogen never installs
 * Podman nor elevates privileges on their behalf. The Machine line follows
 * `shownMachineState`: a host that runs the Engine itself shows none, and is
 * the only one that ever carries host warnings.
 */
export function PodmanStatusCard() {
  const { t } = useTranslation();
  const status = useModeStatus();
  const machinePhase = useMachinePhase();
  if (status === null) return null;
  const { podman, hasContainerProjects, hostWarnings } = status;
  const machine = shownMachineState(status, machinePhase);
  const reason = containerModeUnavailableReason(t, podman);
  const nextStep = containerModeNextStep(t, podman, status);
  const command = containerModeCommand(podman);
  const detail = podman.installed
    ? t("Version {{version}}", { version: podman.version ?? "" })
    : t("Not installed");
  const machineLabel = machineStateLabel(t, machine);
  const machineInTransition = machine !== null && isTransientMachineState(machine);
  // At startup an absent Machine is deliberately not created, creation only
  // happens when a project enters the Container mode: surface it as soon as
  // a project needs it.
  const machineMissingInContainerMode = hasContainerProjects && machine === "absent";

  return (
    <div className="flex items-start gap-3 rounded-lg border border-border p-3">
      <StatusIndicator tone={reason === null ? "active" : "failed"} />
      <div className="flex-1 min-w-0">
        <div className="font-medium text-sm">Podman</div>
        <div className="text-xs text-muted-foreground">{detail}</div>
        {machineLabel !== null && (
          <div className="mt-1 flex items-center gap-1.5 text-xs text-muted-foreground">
            {machineInTransition && <Loader2 className="size-3 animate-spin" />}
            <span>{machineLabel}</span>
          </div>
        )}
        {machineMissingInContainerMode && (
          <div className="mt-1 text-xs text-destructive">
            {t(
              "The default Podman Machine does not exist; switch a project back to Container mode to create it",
            )}
          </div>
        )}
        {hostWarnings.map((warning) => {
          const notice = hostWarningNotice(t, warning);
          return (
            <div key={warning.kind} className="mt-1 text-xs text-warning">
              <div>{notice.message}</div>
              {notice.setting !== null && (
                <code className="mt-1 block select-all whitespace-pre-wrap break-all font-mono text-foreground">
                  {notice.setting}
                </code>
              )}
              {notice.command !== null && (
                <code className="mt-1 block select-all whitespace-pre-wrap break-all font-mono text-foreground">
                  {notice.command}
                </code>
              )}
              {notice.detail !== null && (
                <div className="mt-1 text-muted-foreground">{notice.detail}</div>
              )}
            </div>
          );
        })}
        {reason !== null && (
          <div className="mt-1 text-xs text-destructive">
            <div>{reason}</div>
            {nextStep && <div className="text-muted-foreground">{nextStep}</div>}
            {command !== null && (
              <code className="mt-1 block select-all whitespace-pre-wrap break-all font-mono text-foreground">
                {command}
              </code>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
