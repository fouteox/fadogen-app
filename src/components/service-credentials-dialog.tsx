import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, Copy } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { getServiceCredentials } from "@/lib/api";
import type { ServiceCredentials } from "@/types";

interface ServiceCredentialsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  serviceId: string;
  serviceName: string;
}

export function ServiceCredentialsDialog({
  open,
  onOpenChange,
  serviceId,
  serviceName,
}: ServiceCredentialsDialogProps) {
  const { t } = useTranslation();
  const [credentials, setCredentials] = useState<ServiceCredentials | null>(null);
  const [isLoading, setIsLoading] = useState(false);
  const [hasCopied, setHasCopied] = useState(false);

  useEffect(() => {
    if (open) {
      setIsLoading(true);
      setHasCopied(false);
      getServiceCredentials(serviceId)
        .then(setCredentials)
        .finally(() => setIsLoading(false));
    }
  }, [open, serviceId]);

  const handleCopy = async () => {
    if (!credentials) return;
    try {
      await navigator.clipboard.writeText(credentials.envString);
      setHasCopied(true);
      setTimeout(() => setHasCopied(false), 2000);
    } catch (err) {
      console.error("Failed to copy:", err);
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("Environment Variables")}</DialogTitle>
          <DialogDescription>
            {t("Copy these variables to your .env file for {{service}}.", { service: serviceName })}
          </DialogDescription>
        </DialogHeader>

        {isLoading ? (
          <Skeleton className="h-32 w-full" />
        ) : credentials ? (
          <pre className="rounded-md bg-muted p-4 text-sm font-mono overflow-x-auto whitespace-pre">
            {credentials.envString}
          </pre>
        ) : null}

        <DialogFooter>
          <Button onClick={handleCopy} disabled={isLoading || !credentials}>
            {hasCopied ? (
              <>
                <Check className="size-4 text-success" />
                {t("Copied")}
              </>
            ) : (
              <>
                <Copy className="size-4" />
                {t("Copy")}
              </>
            )}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
