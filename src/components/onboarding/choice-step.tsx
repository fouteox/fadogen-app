import { KeyRound, Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";

interface ChoiceStepProps {
  onNewUser: () => void;
  onExistingUser: () => void;
}

export function ChoiceStep({ onNewUser, onExistingUser }: ChoiceStepProps) {
  const { t } = useTranslation();

  return (
    <>
      <DialogHeader>
        <DialogTitle>{t("Welcome to Fadogen!")}</DialogTitle>
        <DialogDescription>
          {t("To securely protect your data, Fadogen uses a unique encryption key.")}
        </DialogDescription>
      </DialogHeader>

      <div className="flex flex-col gap-4">
        <p className="text-center text-sm text-muted-foreground">
          {t("Do you already have a Fadogen key?")}
        </p>

        <div className="flex gap-3">
          <Button variant="outline" className="flex-1" onClick={onExistingUser}>
            <KeyRound className="mr-2 size-4" />
            {t("Yes, I have a key")}
          </Button>

          <Button className="flex-1" onClick={onNewUser}>
            <Sparkles className="mr-2 size-4" />
            {t("No, I'm new")}
          </Button>
        </div>
      </div>
    </>
  );
}
