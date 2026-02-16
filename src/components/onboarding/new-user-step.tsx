import { useEffect, useRef, useState } from "react";
import { Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";

import {
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { generateAgeKey } from "@/lib/api";
import type { GeneratedIdentity } from "@/types";

interface NewUserStepProps {
  onIdentityGenerated: (identity: GeneratedIdentity) => void;
  onError: (error: string) => void;
}

export function NewUserStep({ onIdentityGenerated, onError }: NewUserStepProps) {
  const { t } = useTranslation();
  const [isGenerating, setIsGenerating] = useState(true);
  const hasStarted = useRef(false);

  useEffect(() => {
    if (hasStarted.current) return;
    hasStarted.current = true;

    async function generate() {
      try {
        const identity = await generateAgeKey();
        onIdentityGenerated(identity);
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
  }, [onIdentityGenerated, onError, t]);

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
