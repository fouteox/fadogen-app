import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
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
import { datastoreQueries } from "@/lib/queries/datastore";
import { useCopyToClipboard } from "@/hooks/use-copy-to-clipboard";

interface EnvVariablesDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  serviceName: string;
  envVariables?: string;
  serviceId?: string;
}

export function EnvVariablesDialog({
  open,
  onOpenChange,
  serviceName,
  envVariables,
  serviceId,
}: EnvVariablesDialogProps) {
  const { t } = useTranslation();
  const { data: credentials, isLoading } = useQuery({
    ...datastoreQueries.credentials(serviceId ?? ""),
    enabled: open && !!serviceId,
  });
  const { hasCopied, copy } = useCopyToClipboard();

  const resolvedEnv = envVariables ?? credentials?.envString;
  const isResolving = !!serviceId && isLoading;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("Environment Variables")}</DialogTitle>
          <DialogDescription>
            {t("Copy these variables to your .env file for {{service}}.", {
              service: serviceName,
            })}
          </DialogDescription>
        </DialogHeader>

        {isResolving ? (
          <Skeleton className="h-32 w-full" />
        ) : resolvedEnv ? (
          <pre className="rounded-md bg-muted p-4 text-sm font-mono overflow-x-auto whitespace-pre">
            {resolvedEnv}
          </pre>
        ) : null}

        <DialogFooter>
          <Button
            onClick={() => resolvedEnv && copy(resolvedEnv)}
            disabled={isResolving || !resolvedEnv}
          >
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
