import { useRef, type ReactNode } from "react";
import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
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
import { FormError } from "@/components/ui/form-error";

interface ConfirmDeleteDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  itemLabel?: string;
  onConfirm: () => void | Promise<void>;
  isLoading?: boolean;
  error?: string;
  children?: ReactNode;
}

export function ConfirmDeleteDialog({
  open,
  onOpenChange,
  title,
  description,
  itemLabel,
  onConfirm,
  isLoading = false,
  error,
  children,
}: ConfirmDeleteDialogProps) {
  const { t } = useTranslation();

  const cancel = useRef<HTMLButtonElement>(null);
  const handleClose = useGuardedDialogClose(isLoading, onOpenChange);

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false} initialFocus={cancel}>
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <AlertTriangle className="size-5 text-destructive" />
            {title}
          </DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>

        {children}

        {itemLabel && (
          <div className="p-4 rounded-lg bg-muted">
            <p className="font-mono text-sm [overflow-wrap:anywhere]">{itemLabel}</p>
          </div>
        )}

        <FormError message={error} />

        <DialogFooter>
          <Button ref={cancel} variant="outline" onClick={handleClose} disabled={isLoading}>
            {t("Cancel")}
          </Button>
          <Button variant="destructive" onClick={onConfirm} disabled={isLoading}>
            {isLoading ? t("Removing...") : t("Remove")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
