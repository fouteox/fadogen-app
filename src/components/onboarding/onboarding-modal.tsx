import { useRef, useState } from "react";

import { Dialog, DialogContent } from "@/components/ui/dialog";
import { useSettings, useUpdateSettings } from "@/hooks/queries/use-settings";
import type { GeneratedIdentity } from "@/types";

import { ChoiceStep } from "./choice-step";
import { ExistingUserStep } from "./existing-user-step";
import { KeyBackupWarning } from "./key-backup-warning";
import { NewUserStep } from "./new-user-step";

type OnboardingStep = "choice" | "new-user" | "existing-user" | "backup-warning";

interface OnboardingState {
  step: OnboardingStep;
  generatedIdentity: GeneratedIdentity | null;
  error: string | null;
}

export function OnboardingModal() {
  const { data: settings, isPlaceholderData } = useSettings();
  const updateSettings = useUpdateSettings();
  const popup = useRef<HTMLDivElement>(null);

  const [state, setState] = useState<OnboardingState>({
    step: "choice",
    generatedIdentity: null,
    error: null,
  });

  // Skip rendering if onboarding is complete or settings are not loaded
  if (isPlaceholderData || !settings || settings.onboardingCompleted) {
    return null;
  }

  const handleNewUser = () => {
    setState((s) => ({ ...s, step: "new-user", error: null }));
  };

  const handleExistingUser = () => {
    setState((s) => ({ ...s, step: "existing-user", error: null }));
  };

  const handleIdentityGenerated = (identity: GeneratedIdentity) => {
    setState((s) => ({
      ...s,
      step: "backup-warning",
      generatedIdentity: identity,
    }));
  };

  const handleError = (error: string) => {
    setState((s) => ({ ...s, error }));
  };

  const handleComplete = async () => {
    await updateSettings.mutateAsync({ onboardingCompleted: true });
    setState({ step: "choice", generatedIdentity: null, error: null });
  };

  const handleBack = () => {
    popup.current?.focus();
    popup.current?.scrollTo(0, 0);
    setState((s) => ({ ...s, step: "choice", error: null }));
  };

  return (
    <Dialog open>
      <DialogContent
        ref={popup}
        initialFocus={popup}
        showCloseButton={false}
        className="motion-reduce:animate-none!"
      >
        {state.step === "choice" && (
          <ChoiceStep onNewUser={handleNewUser} onExistingUser={handleExistingUser} />
        )}

        {state.step === "new-user" && (
          <NewUserStep
            onIdentityGenerated={handleIdentityGenerated}
            onBack={handleBack}
            onError={handleError}
          />
        )}

        {state.step === "existing-user" && (
          <ExistingUserStep onComplete={handleComplete} onBack={handleBack} />
        )}

        {state.step === "backup-warning" && state.generatedIdentity && (
          <KeyBackupWarning identity={state.generatedIdentity} onComplete={handleComplete} />
        )}
      </DialogContent>
    </Dialog>
  );
}
