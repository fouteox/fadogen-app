import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import { toast } from "sonner";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Button } from "@/components/ui/button";
import { ModeSwitchDialog } from "@/components/mode-switch-dialog";
import { useModeStatus, useProjectMode } from "@/hooks/queries/use-mode";
import { useSettings, useUpdateSettings } from "@/hooks/queries/use-settings";
import * as api from "@/lib/api";
import { containerModeNote } from "@/lib/container-mode";
import { dataCopyPhaseLabel } from "@/lib/data-copy";
import { EMPTY_NATIVE_PLAN, isNativePlanEmpty } from "@/lib/native-plan";
import { announcesLinger, containerModeUnavailableReason } from "@/lib/podman";
import { getErrorMessage } from "@/lib/utils";
import { useDataCopyStore } from "@/stores/data-copy";
import type { NativeSwitchPlan } from "@/bindings";
import { DEV_MODE, type DevMode, type Project } from "@/types";

/**
 * The project's own mode (ADR 0025): Native renders it to the PHP-FPM of
 * its version, Container to its pod's published port, and both run side by
 * side with the other projects. Moving into the Container mode switches the
 * pod on; the switch below turns it off again without leaving the mode.
 */
export function ProjectModeSection({ project }: { project: Project }) {
  const { t } = useTranslation();
  const status = useModeStatus();
  const modeMutation = useProjectMode(project.id);
  const { data: settings } = useSettings();
  const updateSettings = useUpdateSettings();
  // The pending gesture: which mode it moves to, and the plan the developer
  // decides on. Going Native the plan IS the gesture, going Container it
  // announces what coming back will take (ADR 0025).
  const [pending, setPending] = useState<{ target: DevMode; plan: NativeSwitchPlan } | null>(null);
  const [computing, setComputing] = useState(false);

  const unavailable = status ? containerModeUnavailableReason(t, status.podman) : null;
  // What the project's data is doing right now, if it is travelling: a
  // logical dump has no size to report, so the backend names its phase
  // (ADR 0025).
  const copyPhase = useDataCopyStore((state) => state.phases[project.id]);
  // The data notice is owed once per project, unless the developer silenced
  // it for every project (ADR 0025).
  const showsDataNotice =
    !project.mode_notice_acknowledged && settings?.modeDataNoticeAcknowledged !== true;
  const isBusy = modeMutation.isPending || updateSettings.isPending || computing;

  const switchTo = (mode: DevMode, planAccepted = false) => {
    modeMutation.mutate(
      { mode, planAccepted },
      {
        onSuccess: () =>
          toast.success(
            mode === DEV_MODE.CONTAINER
              ? t("Project switched to Container mode")
              : t("Project switched to Native mode"),
          ),
        onError: (error) => toast.error(getErrorMessage(error, t("Failed to switch the mode"))),
      },
    );
  };

  if (project.runtime !== "php") {
    const ambiguous = project.runtime === "ambiguous";
    return (
      <div className="space-y-2">
        <h2 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
          {t("Mode")}
        </h2>
        {ambiguous ? (
          <p className="text-sm text-destructive">
            {t(
              "Both Laravel Rust and Laravel Go were detected. Open each application in its own directory.",
            )}
          </p>
        ) : (
          <>
            <div className="flex items-center justify-between gap-3">
              <span className="text-sm">
                {project.runtime === "laravelRust" ? "Laravel Rust" : "Laravel Go"}
              </span>
              {project.mode === DEV_MODE.NATIVE ? (
                <Button
                  size="sm"
                  disabled={isBusy || unavailable !== null}
                  onClick={() => switchTo(DEV_MODE.CONTAINER)}
                >
                  {isBusy && <Loader2 className="size-3 animate-spin" />}
                  {t("Start in Container mode")}
                </Button>
              ) : (
                <span className="text-sm">{t("Container")}</span>
              )}
            </div>
            <p className="text-xs text-muted-foreground">
              {t("The first build can take several minutes. Restart the pod to compile changes.")}
            </p>
            <p className="text-xs text-muted-foreground">{containerModeNote(t)}</p>
            {unavailable && <p className="text-xs text-destructive">{unavailable}</p>}
          </>
        )}
      </div>
    );
  }

  const handleChange = async (value: string | null) => {
    if (value === null || isBusy || value === project.mode) return;
    const target = value as DevMode;
    setComputing(true);
    try {
      if (target === DEV_MODE.NATIVE) {
        // The way back needs the plan. It is read over the network, and a
        // read that fails refuses the gesture: switching blind would leave
        // the project addressing services this machine does not run.
        const plan = await api.planNativeSwitch(project.id);
        if (isNativePlanEmpty(plan)) switchTo(target);
        else setPending({ target, plan });
        return;
      }
      // The way in only announces the plan; the switch itself does not
      // depend on it, so a failed read costs the announcement alone.
      const plan = await api.planNativeSwitch(project.id).catch(() => null);
      if (plan !== null && (showsDataNotice || !isNativePlanEmpty(plan))) {
        setPending({ target, plan });
        return;
      }
      if (plan === null && showsDataNotice) {
        setPending({ target, plan: EMPTY_NATIVE_PLAN });
        return;
      }
      switchTo(target);
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to switch the mode")));
    } finally {
      setComputing(false);
    }
  };

  const confirmPending = async (silenced: boolean) => {
    if (pending === null) return;
    const { target } = pending;
    setPending(null);
    if (target === DEV_MODE.NATIVE) {
      switchTo(target, true);
      return;
    }
    // The acknowledgement lands BEFORE the switch: a failure here would
    // otherwise reopen the notice at every later gesture, or skip it for
    // good on a silenced box that never reached the settings.
    try {
      await api.acknowledgeProjectModeNotice(project.id);
      if (silenced) {
        await updateSettings.mutateAsync({ modeDataNoticeAcknowledged: true });
      }
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to switch the mode")));
      return;
    }
    switchTo(target);
  };

  return (
    <div>
      <h2 className="mb-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">
        {t("Mode")}
      </h2>
      <div className="divide-y divide-border">
        <div className="flex items-center justify-between py-3.5">
          <div className="min-w-0">
            <span className="text-sm">{t("Local mode")}</span>
            <p className="text-xs text-muted-foreground">
              {project.mode === DEV_MODE.CONTAINER
                ? t("Served from this project's pod")
                : t("Served from the PHP-FPM of its version")}
            </p>
            {project.mode === DEV_MODE.CONTAINER && (
              <p className="text-xs text-muted-foreground">{containerModeNote(t)}</p>
            )}
          </div>
          <div className="flex items-center gap-1">
            {isBusy && <Loader2 className="size-3 animate-spin" />}
            <Select value={project.mode} onValueChange={(value) => void handleChange(value)}>
              <SelectTrigger size="sm" className="w-32" disabled={isBusy}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={DEV_MODE.NATIVE}>{t("Native")}</SelectItem>
                <SelectItem value={DEV_MODE.CONTAINER} disabled={unavailable !== null}>
                  {t("Container")}
                </SelectItem>
              </SelectContent>
            </Select>
          </div>
        </div>
        {copyPhase !== undefined && (
          <div className="py-3.5">
            <p className="text-xs text-muted-foreground">{dataCopyPhaseLabel(t, copyPhase)}</p>
          </div>
        )}
        {unavailable !== null && project.mode === DEV_MODE.NATIVE && (
          <div className="py-3.5">
            <p className="text-xs text-muted-foreground">{unavailable}</p>
          </div>
        )}
      </div>

      <ModeSwitchDialog
        open={pending !== null}
        target={pending?.target ?? DEV_MODE.NATIVE}
        plan={pending?.plan ?? null}
        showDataNotice={showsDataNotice}
        announcesLinger={announcesLinger(
          status,
          pending?.target ?? DEV_MODE.NATIVE,
          showsDataNotice,
        )}
        busy={modeMutation.isPending}
        onConfirm={(silenced) => void confirmPending(silenced)}
        onCancel={() => setPending(null)}
      />
    </div>
  );
}
