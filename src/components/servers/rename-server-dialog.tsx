import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useRenameServer } from "@/hooks/queries/use-servers";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { getErrorMessage } from "@/lib/utils";
import type { Server } from "@/types";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { FormError } from "@/components/ui/form-error";

interface RenameServerDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  server: Server;
}

/** Edits a server's display name. The name is the only mutable, non-technical field. */
export function RenameServerDialog({ open, onOpenChange, server }: RenameServerDialogProps) {
  const { t } = useTranslation();
  const rename = useRenameServer();
  const [name, setName] = useState(server.name);

  useDialogReset(open, () => {
    setName(server.name);
    rename.reset();
  });

  const trimmed = name.trim();
  const isSaving = rename.isPending;
  // Nothing to save for a blank or unchanged name.
  const canSave = trimmed !== "" && trimmed !== server.name;
  const error = rename.error ? getErrorMessage(rename.error, t("Failed to rename server")) : null;

  function handleSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (!canSave) return;
    rename.mutate({ serverId: server.id, name: trimmed }, { onSuccess: () => onOpenChange(false) });
  }

  const close = useGuardedDialogClose(isSaving, onOpenChange);
  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("Rename server")}</DialogTitle>
        </DialogHeader>

        <form onSubmit={handleSubmit} className="flex flex-col gap-4">
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="rename-server-name">{t("Server name")}</Label>
            <Input
              id="rename-server-name"
              value={name}
              onChange={(e) => setName(e.target.value)}
              autoFocus
              disabled={isSaving}
            />
          </div>

          <FormError message={error} />

          <DialogFooter>
            <Button variant="outline" type="button" onClick={close} disabled={isSaving}>
              {t("Cancel")}
            </Button>
            <Button type="submit" disabled={isSaving || !canSave}>
              {isSaving ? t("Saving...") : t("Save")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
