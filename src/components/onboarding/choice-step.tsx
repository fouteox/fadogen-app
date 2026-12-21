import { KeyRound, Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { WelcomeLogo } from "./welcome-logo";

interface ChoiceStepProps {
  onNewUser: () => void;
  onExistingUser: () => void;
}

export function ChoiceStep({ onNewUser, onExistingUser }: ChoiceStepProps) {
  const { t } = useTranslation();

  return (
    <>
      <DialogHeader className="text-center">
        <WelcomeLogo />
        <DialogTitle className="text-lg font-semibold tracking-tight text-balance sm:text-xl">
          {t("Welcome to Fadogen!")}
        </DialogTitle>
        <DialogDescription className="text-balance">
          {t("To securely protect your data, Fadogen uses a unique encryption key.")}
        </DialogDescription>
      </DialogHeader>

      <div className="flex flex-col gap-4">
        <p className="text-center text-sm text-muted-foreground">
          {t("Do you already have a Fadogen key?")}
        </p>

        <div className="grid gap-3 min-[450px]:grid-cols-2">
          <Button
            variant="outline"
            className="h-auto min-h-9 whitespace-normal"
            onClick={onExistingUser}
          >
            <KeyRound className="mr-2 size-4" />
            {t("Yes, I have a key")}
          </Button>

          <Button className="h-auto min-h-9 whitespace-normal" onClick={onNewUser}>
            <Sparkles className="mr-2 size-4" />
            {t("No, I'm new")}
          </Button>
        </div>
      </div>
    </>
  );
}
