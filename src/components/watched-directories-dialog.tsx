import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Folder, FolderOpen, Trash2 } from "lucide-react";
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
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { useWatchedDirectoriesStore } from "@/stores/watched-directories";
import type { WatchedDirectory } from "@/types";

interface WatchedDirectoriesDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function WatchedDirectoriesDialog({
  open: isOpen,
  onOpenChange,
}: WatchedDirectoriesDialogProps) {
  const { t } = useTranslation();
  const [deleteTarget, setDeleteTarget] = useState<WatchedDirectory | null>(
    null
  );
  const [deleteError, setDeleteError] = useState<string | null>(null);

  const directories = useWatchedDirectoriesStore((state) => state.directories);
  const isLoading = useWatchedDirectoriesStore((state) => state.isLoading);
  const isOperating = useWatchedDirectoriesStore((state) => state.isOperating);
  const error = useWatchedDirectoriesStore((state) => state.error);
  const add = useWatchedDirectoriesStore((state) => state.add);
  const remove = useWatchedDirectoriesStore((state) => state.remove);

  const handleClose = () => {
    if (!isOperating) {
      onOpenChange(false);
    }
  };

  const handleAdd = async () => {
    await add();
  };

  const handleRevealInExplorer = (path: string) => {
    revealItemInDir(path);
  };

  const handleConfirmDelete = async () => {
    if (!deleteTarget) return;
    try {
      setDeleteError(null);
      await remove(deleteTarget.id);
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
              {t("Manage the directories that Spin watches for projects.")}
            </DialogDescription>
          </DialogHeader>

          {error && <p className="text-sm text-destructive">{error}</p>}

          {isLoading ? (
            <div className="flex items-center justify-center py-8">
              <div className="animate-spin size-6 border-2 border-info border-t-transparent rounded-full" />
            </div>
          ) : directories.length === 0 ? (
            <div className="flex flex-col items-center justify-center py-8 text-center">
              <FolderOpen className="size-12 text-muted-foreground/50 mb-3" />
              <p className="text-sm text-muted-foreground">
                {t("No watched directories")}
              </p>
              <p className="text-xs text-muted-foreground mt-1">
                {t("Add a directory to watch for projects")}
              </p>
            </div>
          ) : (
            <div className="max-h-64 overflow-y-auto -mx-6 px-6">
              <ul className="space-y-1">
                {directories.map((dir) => (
                  <li
                    key={dir.id}
                    className="flex items-center gap-2 p-2 rounded-md"
                  >
                    <Button
                      variant="ghost"
                      size="icon"
                      className="size-8 shrink-0 text-muted-foreground hover:text-foreground"
                      onClick={() => handleRevealInExplorer(dir.path)}
                      title={t("Open in file explorer")}
                    >
                      <Folder className="size-4" />
                    </Button>
                    <span
                      className="text-sm font-mono truncate flex-1"
                      title={dir.path}
                    >
                      {dir.path}
                    </span>
                    <Button
                      variant="ghost"
                      size="icon"
                      className="size-8 shrink-0 text-muted-foreground hover:text-destructive"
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
              {isOperating ? t("Adding...") : t("Add Directory")}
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
        description={t("Your files will not be deleted, only removed from Spin.")}
        itemLabel={deleteTarget?.path}
        onConfirm={handleConfirmDelete}
        isLoading={isOperating}
        error={deleteError ?? undefined}
      />
    </>
  );
}
