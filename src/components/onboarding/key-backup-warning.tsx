import { useState } from "react";
import {
  AlertTriangle,
  Check,
  Copy,
  Eye,
  EyeOff,
  Loader2,
} from "lucide-react";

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
      console.error("Failed to copy:", err);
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
          <DialogTitle>Important : Sauvegardez votre clé</DialogTitle>
        </div>
        <DialogDescription>
          Votre clé privée est le seul moyen d'accéder à vos données
          synchronisées. En cas de perte, aucune récupération n'est possible.
        </DialogDescription>
      </DialogHeader>

      <div className="space-y-4">
        <div className="space-y-2">
          <label htmlFor="user-name" className="text-sm font-medium">
            Votre nom <span className="text-destructive">*</span>
          </label>
          <Input
            id="user-name"
            value={state.userName}
            onChange={(e) => setState((s) => ({ ...s, userName: e.target.value }))}
            placeholder="Jean Dupont"
            autoFocus
          />
          <p className="text-xs text-muted-foreground">
            Ce nom sera utilisé pour vous identifier dans les équipes.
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
            aria-label={state.isKeyVisible ? "Masquer la clé" : "Afficher la clé"}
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
              Copié !
            </>
          ) : (
            <>
              <Copy className="mr-2 size-4" />
              Copier dans le presse-papier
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
            J'ai sauvegardé ma clé dans un endroit sûr (gestionnaire de mots de
            passe, etc.)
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
              Finalisation...
            </>
          ) : (
            "Continuer"
          )}
        </Button>
      </DialogFooter>
    </>
  );
}
