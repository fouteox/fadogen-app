import { useState } from "react";
import { error } from "@tauri-apps/plugin-log";
import { AlertTriangle, Check, Copy, Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { FormError } from "@/components/ui/form-error";
import { DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useCreateTeam } from "@/hooks/queries/use-teams";
import { useUpdateSettings } from "@/hooks/queries/use-settings";
import { createUserBlob } from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { GeneratedIdentity } from "@/types";

interface BackupState {
  userName: string;
  hasCopied: boolean;
  hasConfirmed: boolean;
  isCompleting: boolean;
  error: string | null;
}

interface KeyBackupWarningProps {
  identity: GeneratedIdentity;
  onComplete: () => Promise<void>;
}

export function KeyBackupWarning({ identity, onComplete }: KeyBackupWarningProps) {
  const { t } = useTranslation();
  const createTeam = useCreateTeam();
  const updateSettings = useUpdateSettings();
  const [state, setState] = useState<BackupState>({
    userName: "",
    hasCopied: false,
    hasConfirmed: false,
    isCompleting: false,
    error: null,
  });

  const [created, setCreated] = useState<"none" | "blob" | "team">("none");
  const locked = state.isCompleting || created === "team";
  const words = identity.mnemonic.split(" ");
  const canContinue = state.userName.trim() !== "" && state.hasConfirmed && !state.isCompleting;

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(identity.mnemonic);
      setState((s) => ({ ...s, hasCopied: true }));
    } catch (err) {
      void error(`Failed to copy: ${err}`);
    }
  };

  const handleContinue = async () => {
    if (!canContinue) return;
    setState((s) => ({ ...s, isCompleting: true, error: null }));
    try {
      const userName = state.userName.trim();
      if (created !== "team") {
        await updateSettings.mutateAsync({ userName });
        if (created === "none") {
          await createUserBlob(identity.publicKey);
          setCreated("blob");
        }
        await createTeam.mutateAsync({ name: t("My team"), description: "" });
        setCreated("team");
      }
      await onComplete();
    } catch (err) {
      void error(`Onboarding failed: ${err}`);
      setState((s) => ({
        ...s,
        isCompleting: false,
        error: getErrorMessage(err, t("Failed to complete setup")),
      }));
    }
  };

  return (
    <>
      <DialogHeader>
        <div className="flex items-center gap-2 text-warning">
          <AlertTriangle className="size-5" />
          <DialogTitle>{t("Your recovery phrase")}</DialogTitle>
        </div>
        <DialogDescription>
          {t("Write down these 12 words in order. They are your only way to recover your account.")}
        </DialogDescription>
      </DialogHeader>

      <div className="space-y-4">
        <div className="space-y-2">
          <Label htmlFor="user-name">
            {t("Your name")} <span className="text-destructive">*</span>
          </Label>
          <Input
            id="user-name"
            disabled={locked}
            value={state.userName}
            onChange={(e) => setState((s) => ({ ...s, userName: e.target.value }))}
            placeholder="John Doe"
            autoFocus
          />
          <p className="text-xs text-muted-foreground">
            {t("This name will be used to identify you in teams.")}
          </p>
        </div>

        <div className="grid grid-cols-2 gap-2 min-[450px]:grid-cols-3">
          {words.map((word, i) => (
            <div
              key={i}
              className="flex items-center gap-2 rounded-md border bg-muted/50 px-3 py-2"
            >
              <span className="text-xs font-medium text-muted-foreground w-4 text-right">
                {i + 1}.
              </span>
              <span className="font-mono text-sm [overflow-wrap:anywhere]">{word}</span>
            </div>
          ))}
        </div>

        <Button type="button" variant="outline" className="w-full" onClick={handleCopy}>
          {state.hasCopied ? (
            <>
              <Check className="mr-2 size-4 text-success" />
              {t("Copied!")}
            </>
          ) : (
            <>
              <Copy className="mr-2 size-4" />
              {t("Copy to clipboard")}
            </>
          )}
        </Button>

        <div className="flex cursor-pointer items-start gap-3">
          <Checkbox
            id="confirm-backup"
            disabled={locked}
            checked={state.hasConfirmed}
            onCheckedChange={(checked) =>
              setState((s) => ({ ...s, hasConfirmed: checked === true }))
            }
            className="mt-0.5"
          />
          <Label htmlFor="confirm-backup" className="cursor-pointer font-normal">
            {t("I have written down my recovery phrase")}
          </Label>
        </div>

        <FormError message={state.error} />
      </div>

      <DialogFooter>
        <Button onClick={handleContinue} disabled={!canContinue} className="w-full sm:w-auto">
          {state.isCompleting ? (
            <>
              <Loader2 className="mr-2 size-4 animate-spin" />
              {t("Finalizing...")}
            </>
          ) : created === "team" ? (
            t("Retry")
          ) : (
            t("Continue")
          )}
        </Button>
      </DialogFooter>
    </>
  );
}
