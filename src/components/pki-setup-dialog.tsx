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
import { setupPki } from "@/lib/api";
import type { PkiStatus } from "@/types";
import { getErrorMessage } from "@/lib/utils";

interface Props {
  status: PkiStatus;
  onComplete: () => void;
}

// MissingCertutil is absent from bindings.ts until regenerated on Linux.
// This union ensures the component compiles on all platforms in the meantime.
type AnyPkiStatus = PkiStatus | { status: "MissingCertutil"; install_command: string };

export function PkiSetupDialog({ status, onComplete }: Props) {
  const { t } = useTranslation();
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  const isSubmittingRef = useRef(false);

  const s = status as AnyPkiStatus;
  const isMissingCertutil = s.status === "MissingCertutil";
  const installCommand = isMissingCertutil ? s.install_command : "";

  const handleContinue = async () => {
    if (isSubmittingRef.current) return;
    isSubmittingRef.current = true;
    setIsLoading(true);
    setError(null);
    try {
      await setupPki();
      onComplete();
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

        {isMissingCertutil ? (
          <div className="space-y-3">
            <div className="flex items-start gap-2 text-sm text-muted-foreground">
              <Terminal className="mt-0.5 size-4 shrink-0" />
              <div>
                <p>
                  {t(
                    "certutil is required to install the certificate in Firefox. Install it with:",
                  )}
                </p>
                <code className="mt-1 block rounded bg-muted px-2 py-1 font-mono text-xs">
                  {installCommand}
                </code>
              </div>
            </div>
            <div className="flex items-center gap-2">
              <Checkbox
                id="certutil-confirmed"
                checked={confirmed}
                onCheckedChange={(checked) => setConfirmed(checked === true)}
              />
              <label htmlFor="certutil-confirmed" className="text-sm">
                {t("I understand, continue without certutil")}
              </label>
            </div>
          </div>
        ) : (
          <div className="flex items-center gap-2 text-sm text-muted-foreground">
            <CheckCircle2 className="size-4 text-green-500" />
            {t("All dependencies are installed. Click continue to setup SSL.")}
          </div>
        )}

        {error && <p className="text-sm text-destructive">{error}</p>}

        <DialogFooter>
          <Button
            onClick={handleContinue}
            disabled={isLoading || (isMissingCertutil && !confirmed)}
          >
            {isLoading ? t("Setting up...") : t("Continue")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
