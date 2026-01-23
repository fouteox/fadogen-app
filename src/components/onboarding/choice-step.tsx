import { KeyRound, Sparkles } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";

interface ChoiceStepProps {
  onNewUser: () => void;
  onExistingUser: () => void;
}

export function ChoiceStep({ onNewUser, onExistingUser }: ChoiceStepProps) {
  return (
    <>
      <DialogHeader>
        <DialogTitle>Bienvenue dans Spin !</DialogTitle>
        <DialogDescription>
          Pour synchroniser vos données de manière sécurisée, Spin utilise une
          clé de chiffrement unique.
        </DialogDescription>
      </DialogHeader>

      <div className="flex flex-col gap-4">
        <p className="text-center text-sm text-muted-foreground">
          Avez-vous déjà une clé Spin ?
        </p>

        <div className="flex gap-3">
          <Button variant="outline" className="flex-1" onClick={onExistingUser}>
            <KeyRound className="mr-2 size-4" />
            Oui, j'ai une clé
          </Button>

          <Button className="flex-1" onClick={onNewUser}>
            <Sparkles className="mr-2 size-4" />
            Non, je suis nouveau
          </Button>
        </div>
      </div>
    </>
  );
}
