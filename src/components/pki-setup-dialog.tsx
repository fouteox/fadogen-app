import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { AlertTriangle, Terminal, CheckCircle2 } from "lucide-react";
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
import { setupPki, type PkiStatus } from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";

interface Props {
  status: PkiStatus;
  onComplete: () => void;
}

export function PkiSetupDialog({ status, onComplete }: Props) {
  const { t } = useTranslation();
  const [confirmed, setConfirmed] = useState(false);
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const isSubmittingRef = useRef(false);

  const isMissingCertutil = status.status === "MissingCertutil";
  const installCommand = isMissingCertutil ? status.install_command : "";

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

        {isMissingCertutil && (
          <div className="space-y-4">
            <p className="text-sm text-muted-foreground">
              {t("The following library is required for browser HTTPS support:")}
            </p>
            <div className="flex items-center gap-2 rounded-md bg-muted p-3 font-mono text-sm">
              <Terminal className="size-4 shrink-0" />
              <code>{installCommand}</code>
            </div>
            <div className="flex items-center gap-2">
              <Checkbox
                id="confirmed"
                checked={confirmed}
                onCheckedChange={(checked) => setConfirmed(checked === true)}
                disabled={isLoading}
              />
              <label htmlFor="confirmed" className="text-sm cursor-pointer">
                {t("I have installed the library")}
              </label>
            </div>
          </div>
        )}

        {!isMissingCertutil && (
          <div className="flex items-center gap-2 text-sm text-muted-foreground">
            <CheckCircle2 className="size-4 text-green-500" />
            {t("All dependencies are installed. Click continue to setup SSL.")}
          </div>
        )}

        {error && (
          <p className="text-sm text-destructive">{error}</p>
        )}

        <DialogFooter>
          <Button
            onClick={handleContinue}
            disabled={(isMissingCertutil && !confirmed) || isLoading}
          >
            {isLoading ? t("Setting up...") : t("Continue")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
