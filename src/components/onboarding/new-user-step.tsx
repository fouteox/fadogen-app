import { useEffect, useRef, useState } from "react";
import { Loader2 } from "lucide-react";

import {
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { generateAgeKey } from "@/lib/api";
import type { KeyPair } from "@/types";

interface NewUserStepProps {
  onKeyGenerated: (keyPair: KeyPair) => void;
  onError: (error: string) => void;
}

export function NewUserStep({ onKeyGenerated, onError }: NewUserStepProps) {
  const [isGenerating, setIsGenerating] = useState(true);
  const hasStarted = useRef(false);

  useEffect(() => {
    // Éviter la double génération (StrictMode + dépendances)
    if (hasStarted.current) return;
    hasStarted.current = true;

    async function generate() {
      try {
        const keyPair = await generateAgeKey();
        onKeyGenerated(keyPair);
      } catch (err) {
        setIsGenerating(false);
        onError(
          err instanceof Error
            ? err.message
            : "Erreur lors de la génération de la clé"
        );
      }
    }

    generate();
  }, [onKeyGenerated, onError]);

  return (
    <>
      <DialogHeader>
        <DialogTitle>Génération de votre clé</DialogTitle>
        <DialogDescription>
          Nous créons une clé de chiffrement unique pour sécuriser vos données.
        </DialogDescription>
      </DialogHeader>

      <div className="flex flex-col items-center justify-center py-8">
        {isGenerating ? (
          <>
            <Loader2 className="size-8 animate-spin text-primary" />
            <p className="mt-4 text-sm text-muted-foreground">
              Génération en cours...
            </p>
          </>
        ) : (
          <p className="text-sm text-destructive">
            Une erreur est survenue. Veuillez réessayer.
          </p>
        )}
      </div>
    </>
  );
}
