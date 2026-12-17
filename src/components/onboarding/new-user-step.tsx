import { useEffect, useRef, useState } from "react";
import { Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { generateAgeKey } from "@/lib/api";
import type { GeneratedIdentity } from "@/types";

interface NewUserStepProps {
  onIdentityGenerated: (identity: GeneratedIdentity) => void;
  onError: (error: string) => void;
  onBack: () => void;
}

export function NewUserStep({ onIdentityGenerated, onError, onBack }: NewUserStepProps) {
  const { t } = useTranslation();
  const [isGenerating, setIsGenerating] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const started = useRef(-1);

  useEffect(() => {
    if (started.current === attempt) return;
    started.current = attempt;

    async function generate() {
      try {
        const identity = await generateAgeKey();
        onIdentityGenerated(identity);
      } catch (err) {
        setIsGenerating(false);
        onError(err instanceof Error ? err.message : t("Error generating key"));
      }
    }

    generate();
  }, [attempt, onIdentityGenerated, onError, t]);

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
            <p role="status" className="mt-4 text-sm text-muted-foreground">
              {t("Generating...")}
            </p>
          </>
        ) : (
          <>
            <p role="alert" className="text-sm text-destructive">
              {t("An error occurred. Please try again.")}
            </p>
            <div className="mt-4 flex flex-wrap gap-2">
              <Button variant="outline" onClick={onBack}>
                {t("Back")}
              </Button>
              <Button
                onClick={() => {
                  setIsGenerating(true);
                  setAttempt((i) => i + 1);
                }}
              >
                {t("Retry")}
              </Button>
            </div>
          </>
        )}
      </div>
    </>
  );
}
