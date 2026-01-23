import { useEffect, useRef, useState } from "react";
import { Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";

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
  const { t } = useTranslation();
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
            : t("Error generating key")
        );
      }
    }

    generate();
  }, [onKeyGenerated, onError, t]);

  return (
    <>
      <DialogHeader>
        <DialogTitle>{t("Generating your key")}</DialogTitle>
        <DialogDescription>
          {t("We're creating a unique encryption key to secure your data.")}
        </DialogDescription>
      </DialogHeader>

      <div className="flex flex-col items-center justify-center py-8">
        {isGenerating ? (
          <>
            <Loader2 className="size-8 animate-spin text-primary" />
            <p className="mt-4 text-sm text-muted-foreground">
              {t("Generating...")}
            </p>
          </>
        ) : (
          <p className="text-sm text-destructive">
            {t("An error occurred. Please try again.")}
          </p>
        )}
      </div>
    </>
  );
}
