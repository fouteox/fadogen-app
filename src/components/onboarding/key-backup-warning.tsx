import { useState } from "react";
import { error } from "@tauri-apps/plugin-log";
import {
  AlertTriangle,
  Check,
  Copy,
  Eye,
  EyeOff,
  Loader2,
} from "lucide-react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import {
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { createUserBlob, updateSettings } from "@/lib/api";
import type { KeyPair } from "@/types";

interface BackupState {
  userName: string;
  isKeyVisible: boolean;
  hasCopied: boolean;
  hasConfirmed: boolean;
  isCompleting: boolean;
}

interface KeyBackupWarningProps {
  keyPair: KeyPair;
  onComplete: () => Promise<void>;
}

export function KeyBackupWarning({ keyPair, onComplete }: KeyBackupWarningProps) {
  const { t } = useTranslation();
  const [state, setState] = useState<BackupState>({
    userName: "",
    isKeyVisible: false,
    hasCopied: false,
    hasConfirmed: false,
    isCompleting: false,
  });

  const canContinue = state.userName.trim() !== "" && state.hasConfirmed && !state.isCompleting;

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(keyPair.privateKey);
      setState((s) => ({ ...s, hasCopied: true }));
    } catch (err) {
      void error(`Failed to copy: ${err}`);
    }
  };

  const handleContinue = async () => {
    setState((s) => ({ ...s, isCompleting: true }));
    try {
      const userName = state.userName.trim();
      // Sauvegarder le nom de l'utilisateur
      await updateSettings({ userName });
      // Créer le blob local et la team par défaut avec le nom de l'utilisateur
      await createUserBlob(keyPair.publicKey, userName);
      await onComplete();
    } catch {
      setState((s) => ({ ...s, isCompleting: false }));
    }
  };

  return (
    <>
      <DialogHeader>
        <div className="flex items-center gap-2 text-warning">
          <AlertTriangle className="size-5" />
          <DialogTitle>{t("Important: Back up your key")}</DialogTitle>
        </div>
        <DialogDescription>
          {t("Your private key is the only way to access your synced data. If lost, no recovery is possible.")}
        </DialogDescription>
      </DialogHeader>

      <div className="space-y-4">
        <div className="space-y-2">
          <label htmlFor="user-name" className="text-sm font-medium">
            {t("Your name")} <span className="text-destructive">*</span>
          </label>
          <Input
            id="user-name"
            value={state.userName}
            onChange={(e) => setState((s) => ({ ...s, userName: e.target.value }))}
            placeholder="John Doe"
            autoFocus
          />
          <p className="text-xs text-muted-foreground">
            {t("This name will be used to identify you in teams.")}
          </p>
        </div>

        <div className="relative">
          <Input
            type={state.isKeyVisible ? "text" : "password"}
            value={keyPair.privateKey}
            readOnly
            className="pr-10 font-mono"
          />
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            className="absolute right-1 top-1/2 -translate-y-1/2"
            onClick={() =>
              setState((s) => ({ ...s, isKeyVisible: !s.isKeyVisible }))
            }
            aria-label={state.isKeyVisible ? t("Hide key") : t("Show key")}
          >
            {state.isKeyVisible ? (
              <EyeOff className="size-4" />
            ) : (
              <Eye className="size-4" />
            )}
          </Button>
        </div>

        <Button
          type="button"
          variant="outline"
          className="w-full"
          onClick={handleCopy}
        >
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

        <label className="flex cursor-pointer items-start gap-3">
          <input
            type="checkbox"
            checked={state.hasConfirmed}
            onChange={(e) =>
              setState((s) => ({ ...s, hasConfirmed: e.target.checked }))
            }
            className="mt-1 size-4 rounded border-border"
          />
          <span className="text-sm">
            {t("I have saved my key in a safe place (password manager, etc.)")}
          </span>
        </label>
      </div>

      <DialogFooter>
        <Button
          onClick={handleContinue}
          disabled={!canContinue}
          className="w-full sm:w-auto"
        >
          {state.isCompleting ? (
            <>
              <Loader2 className="mr-2 size-4 animate-spin" />
              {t("Finalizing...")}
            </>
          ) : (
            t("Continue")
          )}
        </Button>
      </DialogFooter>
    </>
  );
}
