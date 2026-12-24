import i18n from "i18next";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { StartupScreen } from "@/components/startup-screen";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { error as logError, warn } from "@tauri-apps/plugin-log";
import { locale } from "@tauri-apps/plugin-os";
import { useQueryClient } from "@tanstack/react-query";
import { postOnboardingInit } from "@/lib/api";
import type { PkiStatus, Theme } from "@/types";
import { identityQueries } from "@/lib/queries/identity";
import { blobQueries } from "@/lib/queries/blob";
import { pkiQueries } from "@/lib/queries/pki";
import { teamKeys } from "@/lib/query-keys";
import { getLanguageFromLocale } from "@/i18n";
import { updateTrayMenu } from "@/lib/tray";
import { useSettings, useUpdateSettings } from "@/hooks/queries/use-settings";
import { useTauriQueryBridge } from "@/hooks/use-tauri-query-bridge";
import { useUpdaterStore } from "@/stores/updater";
import { useThemeStore } from "@/stores/theme";
import { PkiSetupDialog } from "@/components/pki-setup-dialog";

// Preview the intro locally without resetting an existing profile.
const previewIntro = import.meta.env.DEV && import.meta.env.VITE_REPLAY_INTRO === "1";

interface StoreInitializerProps {
  children: ReactNode;
}

async function initializeLanguage(savedLanguage: string | null): Promise<void> {
  if (savedLanguage) {
    await i18n.changeLanguage(savedLanguage);
    return;
  }
  // Detect system locale and set language
  try {
    const systemLocale = await locale();
    const detectedLanguage = getLanguageFromLocale(systemLocale);
    await i18n.changeLanguage(detectedLanguage);
  } catch (err) {
    // Fallback to English if locale detection fails
    await logError(`[i18n] Failed to detect locale, falling back to English: ${err}`);
    await i18n.changeLanguage("en");
  }
}

export function StoreInitializer({ children }: StoreInitializerProps) {
  const { t } = useTranslation();
  const [isReady, setIsReady] = useState(false);
  const [introDone, setIntroDone] = useState(false);
  const finishIntro = useCallback(() => setIntroDone(true), []);
  const [pkiStatus, setPkiStatus] = useState<PkiStatus | null>(null);
  const [pkiReady, setPkiReady] = useState(false);
  const enterWithTrust = (refusedDatabases: string[]) => {
    setPkiReady(true);
    if (refusedDatabases.length) {
      toast.warning(t("Firefox or Chrome could not get the local certificate"), {
        description: refusedDatabases.join(", "),
      });
    }
  };
  const hasCheckedCoherence = useRef(false);
  const hasInitializedStores = useRef(false);
  const hasFinalized = useRef(false);
  const wasOnboardingComplete = useRef<boolean | null>(null);
  const hasCheckedPki = useRef(false);
  const hasCheckedUpdates = useRef(false);

  const queryClient = useQueryClient();

  // TanStack Query for settings
  const { data: settings, isPlaceholderData, error: settingsError } = useSettings();
  const updateSettings = useUpdateSettings();

  // Activate Tauri → Query bridge for event-based invalidation
  useTauriQueryBridge();

  const initializeTheme = useThemeStore((state) => state.initialize);

  const finalizeInitialization = async (language: string | null, theme: Theme): Promise<void> => {
    if (hasFinalized.current) return;
    hasFinalized.current = true;

    await initializeLanguage(language);
    await updateTrayMenu();
    initializeTheme(theme);
    const shouldMinimize = await invoke<boolean>("consume_initial_minimize");
    if (shouldMinimize) {
      const { type: osType } = await import("@tauri-apps/plugin-os");
      if (osType() === "linux") {
        await getCurrentWindow().destroy();
        return;
      }
      setIsReady(true);
      return;
    }
    await getCurrentWindow().show();
    setIsReady(true);
  };

  useEffect(() => {
    // The placeholder says onboarding is not completed. Read as the saved
    // settings, it would make every launch look like the end of onboarding.
    if (!settings || isPlaceholderData) return;

    const initialize = async () => {
      // Coherence check: run once at startup when onboarding is already completed
      if (!hasCheckedCoherence.current && settings.onboardingCompleted) {
        hasCheckedCoherence.current = true;
        const [keyExists, blobExists] = await Promise.all([
          queryClient.query(identityQueries.hasKey()),
          queryClient.query(blobQueries.hasBlob()),
        ]);

        if (!keyExists || !blobExists) {
          void warn("Inconsistent state detected: resetting onboarding");
          updateSettings.mutate({ onboardingCompleted: false });
          await finalizeInitialization(settings.language, settings.theme);
          return;
        }
      }

      // Capture the initial onboarding state (before it can change mid-session)
      if (wasOnboardingComplete.current === null) {
        wasOnboardingComplete.current = settings.onboardingCompleted;
      }

      // Post-onboarding: trigger backend services only if onboarding just completed
      if (settings.onboardingCompleted && !hasInitializedStores.current) {
        hasInitializedStores.current = true;
        if (!wasOnboardingComplete.current) {
          void postOnboardingInit().finally(() => {
            void queryClient.invalidateQueries({ queryKey: teamKeys.all });
          });
        }
      }

      // Finalize only once
      if (!isReady) {
        await finalizeInitialization(settings.language, settings.theme);
      }
    };

    initialize().catch((err) => {
      void logError(`Initialization failed: ${err}`);
      void getCurrentWindow().show();
      setIsReady(true);
    });
  }, [settings, isPlaceholderData, isReady, initializeTheme]);

  // Show window on settings error so user can see the error message
  useEffect(() => {
    if (settingsError) {
      void getCurrentWindow().show();
    }
  }, [settingsError]);

  // Trust can change independently of persisted app settings, so always verify it live.
  useEffect(() => {
    if (!isReady || hasCheckedPki.current) return;
    hasCheckedPki.current = true;

    queryClient
      .query(pkiQueries.status())
      .then((status) => {
        if (status.status === "Ready") {
          enterWithTrust(status.refused_databases);
        } else {
          setPkiStatus(status);
        }
      })
      .catch((err) => {
        logError(`[PKI] Failed to check status: ${err}`);
        setPkiStatus({ status: "NeedsInstallation", certutil_command: null });
      });
  }, [isReady]);

  // Check for updates after app is ready
  useEffect(() => {
    if (!isReady || hasCheckedUpdates.current) return;
    hasCheckedUpdates.current = true;
    useUpdaterStore.getState().checkForUpdates();
  }, [isReady]);

  if (settingsError) {
    return (
      <div className="flex h-screen items-center justify-center">
        <div className="text-center p-4">
          <h1 className="text-lg font-semibold text-destructive">
            {t("Failed to initialize application")}
          </h1>
          <p className="text-sm text-muted-foreground mt-2">{settingsError.message}</p>
          <button
            onClick={() => window.location.reload()}
            className="mt-4 px-4 py-2 bg-info text-info-foreground rounded-md hover:bg-info/90"
          >
            {t("Retry")}
          </button>
        </div>
      </div>
    );
  }

  // Tauri keeps the window hidden until the theme and settings are ready.
  if (!isReady) return null;

  // Run the live certificate check in parallel. Keep the assembled logo on
  // screen if the check takes longer than the animation.
  const onboarding = !settings?.onboardingCompleted;
  const waitingForIntro = (onboarding || previewIntro) && !introDone;
  if (waitingForIntro || (onboarding && !pkiStatus && !pkiReady)) {
    return <StartupScreen onFinish={finishIntro} preview={previewIntro} />;
  }

  // Show PKI setup dialog if needed (blocks until PKI is ready)
  if (pkiStatus && !pkiReady) {
    return <PkiSetupDialog status={pkiStatus} onComplete={enterWithTrust} />;
  }

  return <>{children}</>;
}
