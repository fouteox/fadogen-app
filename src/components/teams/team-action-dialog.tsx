import { useTranslation } from "react-i18next";
import { Plus, UserPlus } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";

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
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("Create or join a team")}</DialogTitle>
          <DialogDescription>
            {t("What would you like to do?")}
          </DialogDescription>
        </DialogHeader>

        <div className="flex flex-col gap-2 py-4">
          <Button variant="outline" className="justify-start" onClick={handleCreate}>
            <Plus className="size-4 mr-2" />
            {t("Create a team")}
          </Button>
          <Button variant="outline" className="justify-start" onClick={handleJoin}>
            <UserPlus className="size-4 mr-2" />
            {t("Join a team")}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
