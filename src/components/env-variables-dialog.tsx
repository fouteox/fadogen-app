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
import { useCopyToClipboard } from "@/hooks/use-copy-to-clipboard";

interface EnvVariablesDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  serviceName: string;
  envVariables: string;
}

export function EnvVariablesDialog({
  open,
  onOpenChange,
  serviceName,
  envVariables,
}: EnvVariablesDialogProps) {
  const { t } = useTranslation();
  const { hasCopied, copy } = useCopyToClipboard();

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

        <pre className="rounded-md bg-muted p-4 text-sm font-mono overflow-x-auto whitespace-pre">
          {envVariables}
        </pre>

        <DialogFooter>
          <Button onClick={() => copy(envVariables)}>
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
