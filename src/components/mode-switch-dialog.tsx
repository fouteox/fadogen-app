import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { AlertTriangle, Download, FileCog } from "lucide-react";
import type { NativePlanBlock } from "@/bindings";
import type { NativePlanWarning, NativeSwitchPlan } from "@/types";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { nativePlanActs, serviceLabel, sharedServiceLabel } from "@/lib/native-plan";
import { DEV_MODE, type DevMode } from "@/types";

/**
 * One sentence per warning, each naming what the project loses and where
 * its data stays. The cases come from the metadata this platform serves,
 * never from its name (ADR 0025).
 */
function warningText(warning: NativePlanWarning, t: TFunction): string {
  switch (warning.kind) {
    case "cacheNotCopied":
      return t(
        "The pod runs {{podService}} {{podMajor}} and the project comes back on {{nativeService}} {{nativeMajor}}: the keys of its cache stay in the pod.",
        {
          podService: serviceLabel(warning.podService),
          podMajor: warning.podMajor,
          nativeService: serviceLabel(warning.nativeService),
          nativeMajor: warning.nativeMajor,
        },
      );
    case "cachePrefixesUnknown":
      return t(
        "Fadogen cannot tell which cache keys belong to this project: they stay on the side they are on, in both directions.",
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
    case "memberNeverFilled":
      return t(
        "The data of {{service}} never reached the pod: the project comes back without copying it, and the native side keeps what it holds. Anything written in the pod since stays in its volume.",
        { service: serviceLabel(warning.service) },
      );
    case "sharedDatabase":
      return t(
        "The database {{database}} of {{service}} is also the one of {{projects}}: coming back replaces it with what the pod holds. Fadogen keeps a backup of what it replaces.",
        {
          database: warning.database,
          service: serviceLabel(warning.service),
          projects: warning.projects.join(", "),
        },
      );
    case "portNotWritable":
      return t(
        "{{service}} comes back on port {{port}}, which your .env only names in a Messenger transport DSN: move it there yourself.",
        { service: serviceLabel(warning.service), port: warning.port },
      );
  }
}

/** Why the project cannot come back native on this system at all. */
function blockText(block: NativePlanBlock, t: TFunction): string {
  switch (block.kind) {
    case "phpUnavailable":
      return t(
        "PHP {{version}} has no native build on this system yet: the project stays in the Container mode until one is published.",
        { version: block.version },
      );
    case "phpEndOfLife":
      return t(
        "PHP {{version}} is past its end of life and has no native build to install: move the project to a supported PHP version to bring it back native.",
        { version: block.version },
      );
  }
}

interface ModeSwitchDialogProps {
  open: boolean;
  /** The mode this gesture moves the project to. */
  target: DevMode;
  plan: NativeSwitchPlan | null;
  /**
   * Whether the data notice itself still has to be shown, which only the
   * Container direction ever asks for: once per project, unless the
   * developer silenced it for every project (ADR 0025).
   */
  showDataNotice: boolean;
  /**
   * Whether the notice also announces the linger the app turns on, decided
   * by the function of the same name in `@/lib/podman`.
   */
  announcesLinger: boolean;
  busy: boolean;
  /** `silenced` is the "do not show this again" box. */
  onConfirm: (silenced: boolean) => void;
  onCancel: () => void;
}

/**
 * What the developer sees before a project changes mode, in both
 * directions, from the one plan that answers both (ADR 0025).
 *
 * Going Native, the plan IS the gesture: nothing is installed and nothing
 * is written to the `.env` until this dialog is confirmed. Going Container,
 * the same plan is the announcement of what coming back will need, shown
 * beside the data notice.
 *
 * The data notice is silenceable; the plan is not. It is a fact about this
 * project on this machine, so it shows at every passage.
 */
export function ModeSwitchDialog({
  open,
  target,
  plan,
  showDataNotice,
  announcesLinger,
  busy,
  onConfirm,
  onCancel,
}: ModeSwitchDialogProps) {
  const { t } = useTranslation();
  const [silenced, setSilenced] = useState(false);
  useDialogReset(open, () => setSilenced(false));
  if (plan === null) return null;
  const toNative = target === DEV_MODE.NATIVE;
  const acts = nativePlanActs(plan);
  // A blocked way back refuses the switch whatever is confirmed, so going
  // Native there is nothing to confirm.
  const refused = toNative && plan.blocked !== null;

  const title = toNative
    ? t("Coming back to the Native mode")
    : showDataNotice
      ? t("Each mode keeps its own data")
      : t("On the way back");

  const description = toNative
    ? plan.blocked !== null
      ? blockText(plan.blocked, t)
      : acts
        ? t(
            "Here is what this machine needs before it serves this project natively; nothing is installed or written until you confirm.",
          )
        : t("This project can come back right away. Here is what it leaves behind on this system.")
    : showDataNotice
      ? t(
          "Native and Container modes each keep their own databases and caches. Switching copies your project's database into the mode it moves to, then the two storages go their own way: what you write on one side never reaches the other, and switching back copies it again. The copy needs a native instance of your project's engine on the port its .env names; without one the member starts empty, and you run your migrations there.",
        )
      : t("Switching is fine. Here is what coming back to the Native mode will take.");

  return (
    <Dialog open={open} onOpenChange={(next) => !next && onCancel()}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            {!toNative && showDataNotice && <AlertTriangle className="size-5 text-warning" />}
            {title}
          </DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>

        {announcesLinger && (
          <p className="text-sm text-muted-foreground">
            {t(
              "Fadogen turns on lingering for your user, so your pods keep running after you log out and come back when this machine boots. It is a setting of your user account: it stays on after Fadogen is gone, until you run loginctl disable-linger.",
            )}
          </p>
        )}

        {!toNative && showDataNotice && acts && (
          <p className="text-sm text-muted-foreground">
            {t("Coming back to the Native mode will take this.")}
          </p>
        )}

        {!toNative && plan.blocked !== null && (
          <p className="flex gap-2 text-sm text-muted-foreground">
            <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-warning" />
            <span>{blockText(plan.blocked, t)}</span>
          </p>
        )}

        {!refused && (plan.phpInstall !== null || plan.installs.length > 0) && (
          <div className="space-y-2">
            <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
              {t("To install")}
            </h3>
            <ul className="space-y-1.5">
              {plan.phpInstall !== null && (
                <li className="flex gap-2 text-sm">
                  <Download className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />
                  <span>{t("PHP {{version}}", { version: plan.phpInstall })}</span>
                </li>
              )}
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

        {!refused && plan.envWrites.length > 0 && (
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

        {!refused && plan.warnings.length > 0 && (
          <ul className="space-y-2">
            {plan.warnings.map((warning, index) => (
              <li
                // The plan is a computed list with no identity of its own;
                // its order is what the backend fixed.
                key={`${warning.kind}-${index}`}
                className="flex gap-2 text-xs text-muted-foreground"
              >
                <AlertTriangle className="mt-0.5 size-3.5 shrink-0 text-warning" />
                <span>{warningText(warning, t)}</span>
              </li>
            ))}
          </ul>
        )}

        {showDataNotice && !toNative && (
          <div className="flex items-center gap-2">
            <Checkbox
              id="mode-data-notice-silenced"
              checked={silenced}
              onCheckedChange={(checked) => setSilenced(checked === true)}
            />
            <Label htmlFor="mode-data-notice-silenced" className="font-normal">
              {t("Do not show this again for any project")}
            </Label>
          </div>
        )}

        <DialogFooter>
          <Button variant="outline" onClick={onCancel} disabled={busy}>
            {t("Cancel")}
          </Button>
          <Button onClick={() => onConfirm(silenced)} disabled={busy || refused}>
            {toNative
              ? acts && !refused
                ? t("Install and switch")
                : t("Switch to Native mode")
              : t("Switch to Container mode")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
