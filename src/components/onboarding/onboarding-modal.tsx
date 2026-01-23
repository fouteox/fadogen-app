import { useState } from "react";

import { Dialog, DialogContent } from "@/components/ui/dialog";
import { useSettingsStore } from "@/stores/settings";
import type { KeyPair } from "@/types";

import { ChoiceStep } from "./choice-step";
import { ExistingUserStep } from "./existing-user-step";
import { KeyBackupWarning } from "./key-backup-warning";
import { NewUserStep } from "./new-user-step";

type OnboardingStep = "choice" | "new-user" | "existing-user" | "backup-warning";

interface OnboardingState {
  step: OnboardingStep;
  generatedKeyPair: KeyPair | null;
  error: string | null;
}

export function OnboardingModal() {
  const settings = useSettingsStore((state) => state.settings);
  const updateSettings = useSettingsStore((state) => state.updateSettings);

  const [state, setState] = useState<OnboardingState>({
    step: "choice",
    generatedKeyPair: null,
    error: null,
  });

  // Ne pas afficher si onboarding complété ou settings non chargées
  if (!settings || settings.onboardingCompleted) {
    return null;
  }

  const handleNewUser = () => {
    setState((s) => ({ ...s, step: "new-user", error: null }));
  };

  const handleExistingUser = () => {
    setState((s) => ({ ...s, step: "existing-user", error: null }));
  };

  const handleKeyGenerated = (keyPair: KeyPair) => {
    setState((s) => ({
      ...s,
      step: "backup-warning",
      generatedKeyPair: keyPair,
    }));
  };

  const handleError = (error: string) => {
    setState((s) => ({ ...s, error }));
  };

  const handleComplete = async () => {
    await updateSettings({ onboardingCompleted: true });
  };

  const handleBack = () => {
    setState((s) => ({ ...s, step: "choice", error: null }));
  };

  return (
    <Dialog open>
      <DialogContent showCloseButton={false}>
        {state.step === "choice" && (
          <ChoiceStep
            onNewUser={handleNewUser}
            onExistingUser={handleExistingUser}
          />
        )}

        {state.step === "new-user" && (
          <NewUserStep
            onKeyGenerated={handleKeyGenerated}
            onError={handleError}
          />
        )}

        {state.step === "existing-user" && (
          <ExistingUserStep onComplete={handleComplete} onBack={handleBack} />
        )}

        {state.step === "backup-warning" && state.generatedKeyPair && (
          <KeyBackupWarning
            keyPair={state.generatedKeyPair}
            onComplete={handleComplete}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}
