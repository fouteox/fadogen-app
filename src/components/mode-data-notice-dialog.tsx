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

interface ModeDataNoticeDialogProps {
  open: boolean;
  /** `silenced` is the "do not show this again" box, ticked for every project. */
  onConfirm: (silenced: boolean) => void;
  onCancel: () => void;
}

/**
 * Warns before a project's first passage into the Container mode: each mode
 * owns that project's services' data, and the two storages diverge from the
 * switch on (ADR 0025).
 *
 * It opens once per project, where the consequence is real. The checkbox is
 * for the developer who already knows: ticked, it silences the notice for
 * every project at once.
 */
export function ModeDataNoticeDialog({ open, onConfirm, onCancel }: ModeDataNoticeDialogProps) {
  const { t } = useTranslation();
  const [silenced, setSilenced] = useState(false);

  return (
    <Dialog open={open} onOpenChange={(next) => !next && onCancel()}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <AlertTriangle className="size-5 text-warning" />
            {t("Each mode keeps its own data")}
          </DialogTitle>
          <DialogDescription>
            {t(
              "Native and Container modes each keep their own databases and caches: switching moves the runtime, not the data. Your domains and .env files stay the same, and each project's database is created empty on its first start in Container mode, so run your migrations and seeders there.",
            )}
          </DialogDescription>
        </DialogHeader>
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
