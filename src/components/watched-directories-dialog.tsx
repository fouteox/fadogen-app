import { useState } from "react";
import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
import { useTranslation } from "react-i18next";
import { Folder, FolderOpen, Trash2 } from "lucide-react";
import { Spinner } from "@/components/ui/spinner";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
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
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import {
  useWatchedDirectories,
  useAddWatchedDirectory,
  useRemoveWatchedDirectory,
} from "@/hooks/queries/use-watched-directories";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { getErrorMessage } from "@/lib/utils";
import { isAppError, type WatchedDirectory } from "@/types";

interface WatchedDirectoriesDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function WatchedDirectoriesDialog({
  open: isOpen,
  onOpenChange,
}: WatchedDirectoriesDialogProps) {
  const { t } = useTranslation();
  const [deleteTarget, setDeleteTarget] = useState<WatchedDirectory | null>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);

  const { data: directories = [], isLoading, error } = useWatchedDirectories();
  const addDirectory = useAddWatchedDirectory();
  const removeDirectory = useRemoveWatchedDirectory();

  const isOperating = addDirectory.isPending || removeDirectory.isPending;

  const handleClose = useGuardedDialogClose(isOperating, onOpenChange);

  const [actionError, setActionError] = useState<string | null>(null);
  useDialogReset(isOpen, () => setActionError(null));

  const handleAdd = () => {
    setActionError(null);
    addDirectory.mutate(undefined, {
      onError: (err) => {
        // The native picker reports cancellation as a watcher error.
        if (
          isAppError(err) &&
          err.kind === "watcherError" &&
          err.args?.detail === "No folder selected"
        )
          return;
        setActionError(getErrorMessage(err, t("An error occurred. Please try again.")));
      },
    });
  };

  const handleRevealInExplorer = (path: string) => {
    setActionError(null);
    void revealItemInDir(path).catch(() => setActionError(t("Failed to open folder")));
  };

  const handleConfirmDelete = async () => {
    if (!deleteTarget) return;
    try {
      setDeleteError(null);
      await removeDirectory.mutateAsync(deleteTarget.id);
      setDeleteTarget(null);
    } catch {
      setDeleteError(t("Failed to remove directory"));
    }
  };

  return (
    <>
      <Dialog open={isOpen} onOpenChange={handleClose}>
        <DialogContent showCloseButton={false}>
          <DialogHeader>
            <DialogTitle>{t("Watched Directories")}</DialogTitle>
            <DialogDescription>
              {t("Manage the directories that Fadogen watches for projects.")}
            </DialogDescription>
          </DialogHeader>

          <FormError
            message={
              actionError ??
              (error && getErrorMessage(error, t("An error occurred. Please try again.")))
            }
          />

          {isLoading ? (
            <div className="flex items-center justify-center py-8">
              <Spinner className="size-6" />
            </div>
          ) : directories.length === 0 ? (
            <div className="flex flex-col items-center justify-center py-8 text-center">
              <FolderOpen className="size-12 text-muted-foreground/50 mb-3" />
              <p className="text-sm text-muted-foreground">{t("No watched directories")}</p>
              <p className="text-xs text-muted-foreground mt-1">
                {t("Add a directory to watch for projects")}
              </p>
            </div>
          ) : (
            <div className="max-h-64 overflow-y-auto -mx-6 px-6">
              <ul className="space-y-1">
                {directories.map((dir) => (
                  <li key={dir.id} className="flex items-center gap-2 p-2 rounded-md">
                    <Button
                      variant="ghost"
                      size="icon"
                      className="size-8 shrink-0 text-muted-foreground hover:text-foreground"
                      aria-label={t("Open in file explorer") + " " + dir.path}
                      onClick={() => handleRevealInExplorer(dir.path)}
                      title={t("Open in file explorer")}
                    >
                      <Folder className="size-4" />
                    </Button>
                    <span
                      className="text-sm font-mono truncate-start min-w-0 flex-1"
                      title={dir.path}
                    >
                      {dir.path}
                    </span>
                    <Button
                      variant="ghost"
                      size="icon"
                      className="size-8 shrink-0 text-muted-foreground hover:text-destructive"
                      aria-label={t("Remove Watched Directory") + " " + dir.path}
                      title={t("Remove Watched Directory")}
                      onClick={() => setDeleteTarget(dir)}
                      disabled={isOperating}
                    >
                      <Trash2 className="size-4" />
                    </Button>
                  </li>
                ))}
              </ul>
            </div>
          )}

          <DialogFooter>
            <Button variant="outline" onClick={handleClose} disabled={isOperating}>
              {t("Close")}
            </Button>
            <Button onClick={handleAdd} disabled={isOperating}>
              {addDirectory.isPending ? t("Adding...") : t("Add Directory")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <ConfirmDeleteDialog
        open={deleteTarget !== null}
        onOpenChange={(open) => {
          if (!open) {
            setDeleteTarget(null);
            setDeleteError(null);
          }
        }}
        title={t("Remove Watched Directory")}
        description={t("Your files will not be deleted, only removed from Fadogen.")}
        itemLabel={deleteTarget?.path}
        onConfirm={handleConfirmDelete}
        isLoading={isOperating}
        error={deleteError ?? undefined}
      />
    </>
  );
}
