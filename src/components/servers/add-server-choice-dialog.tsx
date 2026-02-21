import { useTranslation } from "react-i18next";
import { Monitor, Cloud } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";

interface AddServerChoiceDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  hasVpsIntegrations: boolean;
  onCustom: () => void;
  onProvider: () => void;
}

export function AddServerChoiceDialog({
  open,
  onOpenChange,
  hasVpsIntegrations,
  onCustom,
  onProvider,
}: AddServerChoiceDialogProps) {
  const { t } = useTranslation();

  const handleCustom = () => {
    onOpenChange(false);
    onCustom();
  };

  const handleProvider = () => {
    onOpenChange(false);
    onProvider();
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("Add server")}</DialogTitle>
          <DialogDescription>{t("Choose how to add a server.")}</DialogDescription>
        </DialogHeader>
        <div className="grid grid-cols-2 gap-3">
          <button
            type="button"
            onClick={handleCustom}
            className="flex flex-col items-center gap-2 rounded-lg border p-4 text-center transition-colors hover:border-primary hover:bg-primary/5"
          >
            <Monitor className="size-8 text-muted-foreground" />
            <span className="text-sm font-medium">{t("Custom SSH")}</span>
            <span className="text-xs text-muted-foreground">
              {t("Connect to an existing server via SSH.")}
            </span>
          </button>
          <button
            type="button"
            disabled={!hasVpsIntegrations}
            onClick={handleProvider}
            className="flex flex-col items-center gap-2 rounded-lg border p-4 text-center transition-colors hover:border-primary hover:bg-primary/5 disabled:opacity-50 disabled:cursor-not-allowed"
          >
            <Cloud className="size-8 text-muted-foreground" />
            <span className="text-sm font-medium">{t("Cloud provider")}</span>
            <span className="text-xs text-muted-foreground">
              {hasVpsIntegrations
                ? t("Create a new server on a cloud provider.")
                : t("Configure a VPS integration first.")}
            </span>
          </button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
