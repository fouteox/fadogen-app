import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { AlertTriangle, CheckCircle2, Terminal } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { FormError } from "@/components/ui/form-error";
import { setupPki } from "@/lib/api";
import type { PkiStatus } from "@/types";
import { getErrorMessage } from "@/lib/utils";

interface Props {
  status: PkiStatus;
  /** Takes the browser databases that refused the certificate. */
  onComplete: (refusedDatabases: string[]) => void;
}

export function PkiSetupDialog({ status, onComplete }: Props) {
  const { t } = useTranslation();
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  const isSubmittingRef = useRef(false);

  const certutilCommand = status.status === "NeedsInstallation" ? status.certutil_command : null;

  const handleContinue = async () => {
    if (isSubmittingRef.current) return;
    isSubmittingRef.current = true;
    setIsLoading(true);
    setError(null);
    try {
      onComplete(await setupPki());
      // Don't reset ref or loading state here - component will unmount
    } catch (e) {
      setError(getErrorMessage(e, t("Failed to setup PKI")));
      setIsLoading(false);
      isSubmittingRef.current = false;
    }
  };

  return (
    <Dialog open={true}>
      <DialogContent showCloseButton={false} className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <AlertTriangle className="size-5 text-warning" />
            {t("SSL Certificate Setup")}
          </DialogTitle>
          <DialogDescription>
            {t("A local SSL certificate will be created for HTTPS development.")}
          </DialogDescription>
        </DialogHeader>

        {certutilCommand ? (
          <div className="space-y-3">
            <div className="flex items-start gap-2 text-sm text-muted-foreground">
              <Terminal className="mt-0.5 size-4 shrink-0" />
              <div>
                <p>
                  {t(
                    "Firefox and Chrome only trust the certificate once certutil is installed. Install it with:",
                  )}
                </p>
                <code className="mt-1 block rounded bg-muted px-2 py-1 font-mono text-xs">
                  {certutilCommand}
                </code>
              </div>
            </div>
            <div className="flex items-center gap-2">
              <Checkbox
                id="certutil-confirmed"
                disabled={isLoading}
                checked={confirmed}
                onCheckedChange={(checked) => setConfirmed(checked === true)}
              />
              <Label htmlFor="certutil-confirmed" className="font-normal">
                {t("I understand, continue without certutil")}
              </Label>
            </div>
          </div>
        ) : (
          <div className="flex items-center gap-2 text-sm text-muted-foreground">
            <CheckCircle2 className="size-4 text-green-500" />
            {t("All dependencies are installed. Click continue to setup SSL.")}
          </div>
        )}

        <FormError message={error} />

        <DialogFooter>
          <Button
            onClick={handleContinue}
            disabled={isLoading || (certutilCommand !== null && !confirmed)}
          >
            {isLoading ? t("Setting up...") : t("Continue")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
