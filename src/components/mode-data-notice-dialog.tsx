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

interface ModeDataNoticeDialogProps {
  open: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

/**
 * Warns once before the first switch to Container mode: each mode owns its
 * services' data, the switch only promises the runtime (ADR 0016).
 */
export function ModeDataNoticeDialog({ open, onConfirm, onCancel }: ModeDataNoticeDialogProps) {
  const { t } = useTranslation();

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
        <DialogFooter>
          <Button variant="outline" onClick={onCancel}>
            {t("Cancel")}
          </Button>
          <Button onClick={onConfirm}>{t("Switch to Container mode")}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
