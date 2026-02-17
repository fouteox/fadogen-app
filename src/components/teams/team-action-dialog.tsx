import { useTranslation } from "react-i18next";
import { Plus, UserPlus } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";

interface TeamActionDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCreateTeam: () => void;
  onJoinTeam: () => void;
}

export function TeamActionDialog({
  open,
  onOpenChange,
  onCreateTeam,
  onJoinTeam,
}: TeamActionDialogProps) {
  const { t } = useTranslation();

  const handleCreate = () => {
    onOpenChange(false);
    onCreateTeam();
  };

  const handleJoin = () => {
    onOpenChange(false);
    onJoinTeam();
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("Create or join a team")}</DialogTitle>
          <DialogDescription>
            {t("What would you like to do?")}
          </DialogDescription>
        </DialogHeader>

        <div className="grid grid-cols-2 gap-3">
          <button
            type="button"
            onClick={handleCreate}
            className="flex flex-col items-center gap-2 rounded-lg border p-4 text-center transition-colors hover:border-primary hover:bg-primary/5"
          >
            <Plus className="size-8 text-muted-foreground" />
            <span className="text-sm font-medium">{t("Create a team")}</span>
            <span className="text-xs text-muted-foreground">
              {t("Start a new team and invite members")}
            </span>
          </button>
          <button
            type="button"
            onClick={handleJoin}
            className="flex flex-col items-center gap-2 rounded-lg border p-4 text-center transition-colors hover:border-primary hover:bg-primary/5"
          >
            <UserPlus className="size-8 text-muted-foreground" />
            <span className="text-sm font-medium">{t("Join a team")}</span>
            <span className="text-xs text-muted-foreground">
              {t("Join an existing team with an invite code")}
            </span>
          </button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
