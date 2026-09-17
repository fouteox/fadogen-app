import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { AlertTriangle, Download, FileCog } from "lucide-react";
import type { NativePlanWarning, NativeSwitchPlan } from "@/bindings";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { serviceLabel, sharedServiceLabel } from "@/lib/native-plan";

/**
 * One sentence per warning, each naming what the project loses and where
 * its data stays. The cases come from the metadata this platform serves,
 * never from its name (ADR 0025).
 */
function warningText(warning: NativePlanWarning, t: TFunction): string {
  switch (warning.kind) {
    case "cacheEngineUnavailable":
      return t(
        "{{service}} has no native build on this system: the project comes back on {{fallback}}, and the keys of its cache stay in its pod.",
        {
          service: serviceLabel(warning.service),
          fallback: serviceLabel(warning.fallback),
        },
      );
    case "memberMajorUnavailable":
      return warning.fallback === null
        ? t(
            "{{service}} has no native build on this system: this service does not come back, and its data stays in the pod.",
            { service: serviceLabel(warning.service) },
          )
        : t(
            "{{service}} {{major}} has no native build on this system: the project comes back on {{service}} {{fallback}}, and its data stays in the pod.",
            {
              service: serviceLabel(warning.service),
              major: warning.major,
              fallback: warning.fallback,
            },
          );
    case "sharedServiceUnavailable":
      return t(
        "{{service}} has no native build on this system: it runs in the project's pod and does not come back.",
        { service: sharedServiceLabel(warning.service) },
      );
    case "portNotWritable":
      return t(
        "{{service}} comes back on port {{port}}, which your .env only names in a Messenger transport DSN: move it there yourself.",
        { service: serviceLabel(warning.service), port: warning.port },
      );
  }
}

/** The warnings of a plan, shown by both directions of the switch. */
export function NativePlanWarnings({ warnings }: { warnings: NativePlanWarning[] }) {
  const { t } = useTranslation();
  if (warnings.length === 0) return null;
  return (
    <ul className="space-y-2">
      {warnings.map((warning, index) => (
        <li
          // The plan is a computed list with no identity of its own; its
          // order is what the backend fixed.
          key={`${warning.kind}-${index}`}
          className="flex gap-2 text-xs text-muted-foreground"
        >
          <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-warning" />
          <span>{warningText(warning, t)}</span>
        </li>
      ))}
    </ul>
  );
}

interface NativeSwitchPlanDialogProps {
  open: boolean;
  plan: NativeSwitchPlan | null;
  busy: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

/**
 * The plan a project's return to the Native mode needs, validated before
 * anything is installed and before the `.env` is written (ADR 0025).
 */
export function NativeSwitchPlanDialog({
  open,
  plan,
  busy,
  onConfirm,
  onCancel,
}: NativeSwitchPlanDialogProps) {
  const { t } = useTranslation();
  if (plan === null) return null;
  const acts = plan.installs.length > 0 || plan.envWrites.length > 0;

  return (
    <Dialog open={open} onOpenChange={(next) => !next && onCancel()}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("Coming back to the Native mode")}</DialogTitle>
          <DialogDescription>
            {acts
              ? t(
                  "This project runs its database and its cache in its pod. Here is what this machine needs before it serves them natively; nothing is installed or written until you confirm.",
                )
              : t(
                  "This project can come back right away. Here is what it leaves behind on this system.",
                )}
          </DialogDescription>
        </DialogHeader>

        {plan.installs.length > 0 && (
          <div className="space-y-2">
            <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
              {t("To install")}
            </h3>
            <ul className="space-y-1.5">
              {plan.installs.map((install) => (
                <li key={install.serviceType} className="flex gap-2 text-sm">
                  <Download className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />
                  <span>
                    {t("{{service}} {{major}}, on port {{port}}", {
                      service: serviceLabel(install.serviceType),
                      major: install.major,
                      port: install.port,
                    })}
                  </span>
                </li>
              ))}
            </ul>
          </div>
        )}

        {plan.envWrites.length > 0 && (
          <div className="space-y-2">
            <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
              {t("To write in the .env")}
            </h3>
            <ul className="space-y-1.5">
              {plan.envWrites.map((write) => (
                <li key={write.key} className="flex gap-2 text-sm">
                  <FileCog className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />
                  <span>
                    {t("{{key}}, on port {{port}}", { key: write.key, port: write.port })}
                  </span>
                </li>
              ))}
            </ul>
          </div>
        )}

        <NativePlanWarnings warnings={plan.warnings} />

        <DialogFooter>
          <Button variant="outline" onClick={onCancel} disabled={busy}>
            {t("Cancel")}
          </Button>
          <Button onClick={onConfirm} disabled={busy}>
            {acts ? t("Install and switch") : t("Switch to Native mode")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
