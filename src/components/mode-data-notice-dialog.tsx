import { useState } from "react";
import { useTranslation } from "react-i18next";
import { AlertTriangle } from "lucide-react";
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
import { NativePlanWarnings } from "@/components/native-switch-plan-dialog";
import type { NativePlanWarning } from "@/bindings";

interface ModeDataNoticeDialogProps {
  open: boolean;
  /**
   * What this project would leave behind on its way back to the Native
   * mode, computed from this platform's metadata: announced on the way in,
   * where the developer can still decide (ADR 0025).
   */
  warnings: NativePlanWarning[];
  /** Whether the data notice itself still has to be shown for this project. */
  showDataNotice: boolean;
  /** `silenced` is the "do not show this again" box, ticked for every project. */
  onConfirm: (silenced: boolean) => void;
  onCancel: () => void;
}

/**
 * Warns before a project's first passage into the Container mode: each mode
 * owns that project's services' data, and the two storages diverge from the
 * switch on (ADR 0025).
 *
 * The data notice opens once per project, where the consequence is real,
 * and its checkbox silences it for every project at once. The warnings
 * about the way back are not silenced with it: they are facts about this
 * project on this machine, and they show at every passage.
 */
export function ModeDataNoticeDialog({
  open,
  warnings,
  showDataNotice,
  onConfirm,
  onCancel,
}: ModeDataNoticeDialogProps) {
  const { t } = useTranslation();
  const [silenced, setSilenced] = useState(false);

  return (
    <Dialog open={open} onOpenChange={(next) => !next && onCancel()}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <AlertTriangle className="size-5 text-warning" />
            {showDataNotice ? t("Each mode keeps its own data") : t("On the way back")}
          </DialogTitle>
          <DialogDescription>
            {showDataNotice
              ? t(
                  "Native and Container modes each keep their own databases and caches: switching moves the runtime, not the data. Your domains and .env files stay the same, and each project's database is created empty on its first start in Container mode, so run your migrations and seeders there.",
                )
              : t("Switching is fine. Coming back to the Native mode will leave this behind.")}
          </DialogDescription>
        </DialogHeader>
        {showDataNotice && warnings.length > 0 && (
          <p className="text-sm text-muted-foreground">
            {t("Coming back to the Native mode will also leave this behind.")}
          </p>
        )}
        <NativePlanWarnings warnings={warnings} />
        {showDataNotice && (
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
          <Button variant="outline" onClick={onCancel}>
            {t("Cancel")}
          </Button>
          <Button onClick={() => onConfirm(silenced)}>{t("Switch to Container mode")}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
