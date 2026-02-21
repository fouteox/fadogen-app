import i18n from "i18next";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { debug, error as logError, warn } from "@tauri-apps/plugin-log";
import { locale } from "@tauri-apps/plugin-os";
import { useQueryClient } from "@tanstack/react-query";
import { postOnboardingInit, type PkiStatus } from "@/lib/api";
import { identityQueries } from "@/lib/queries/identity";
import { blobQueries } from "@/lib/queries/blob";
import { pkiQueries } from "@/lib/queries/pki";
import { teamKeys } from "@/lib/query-keys";
import { getLanguageFromLocale } from "@/i18n";
import { updateTrayMenu } from "@/lib/tray";
import { useSettings, useUpdateSettings } from "@/hooks/queries/use-settings";
import { useTauriQueryBridge } from "@/hooks/use-tauri-query-bridge";
import { useDownloadProgressListeners } from "@/hooks/use-download-progress-listeners";
import { useDatastoreOpsListeners } from "@/hooks/use-datastore-ops-listeners";
import { useUpdaterStore } from "@/stores/updater";
import { useThemeStore } from "@/stores/theme";
import { PkiSetupDialog } from "@/components/pki-setup-dialog";
import type { Theme } from "@/types";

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
  const [pkiStatus, setPkiStatus] = useState<PkiStatus | null>(null);
  const [pkiReady, setPkiReady] = useState(false);
  const hasCheckedCoherence = useRef(false);
  const hasInitializedStores = useRef(false);
  const wasOnboardingComplete = useRef<boolean | null>(null);
  const hasCheckedPki = useRef(false);
  const hasCheckedUpdates = useRef(false);

  const queryClient = useQueryClient();

  // TanStack Query for settings
  const { data: settings, isLoading, error: settingsError } = useSettings();
  const updateSettings = useUpdateSettings();

  // Activate Tauri → Query bridge for event-based invalidation
  useTauriQueryBridge();

  // Register Tauri event listeners for transient UI state
  useDownloadProgressListeners();
  useDatastoreOpsListeners();

  const initializeTheme = useThemeStore((state) => state.initialize);

  const checkForUpdates = useUpdaterStore((state) => state.checkForUpdates);

  const finalizeInitialization = async (language: string | null, theme: Theme): Promise<void> => {
    await initializeLanguage(language);
    await updateTrayMenu();

    if (await invoke<boolean>("consume_initial_minimize")) {
      await getCurrentWindow().destroy();
      return;
    }

    initializeTheme(theme);
    setIsReady(true);
  };

  useEffect(() => {
    if (!settings || isLoading) return;

    const initialize = async () => {
      // Coherence check: run once at startup when onboarding is already completed
      if (!hasCheckedCoherence.current && settings.onboardingCompleted) {
        hasCheckedCoherence.current = true;
        const [keyExists, blobExists] = await Promise.all([
          queryClient.fetchQuery(identityQueries.hasKey()),
          queryClient.fetchQuery(blobQueries.hasBlob()),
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
          void debug("[StoreInitializer] Calling postOnboardingInit...");
          void postOnboardingInit().finally(() => {
            void debug("[StoreInitializer] postOnboardingInit done, invalidating team queries");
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
      setIsReady(true);
    });
  }, [settings, isLoading, isReady, initializeTheme]);

  // Check PKI status after app is ready (skip if already completed once)
  useEffect(() => {
    if (!isReady || hasCheckedPki.current) return;
    hasCheckedPki.current = true;

    if (settings?.pkiCompleted) {
      setPkiReady(true);
      return;
    }

    queryClient
      .fetchQuery(pkiQueries.status())
      .then((status) => {
        if (status.status === "Ready") {
          setPkiReady(true);
        } else {
          setPkiStatus(status);
        }
      })
      .catch((err) => {
        logError(`[PKI] Failed to check status: ${err}`);
        setPkiReady(true); // Continue anyway on error
      });
  }, [isReady, settings?.pkiCompleted]);

  // Check for updates after app is ready
  useEffect(() => {
    if (!isReady || hasCheckedUpdates.current) return;
    hasCheckedUpdates.current = true;
    checkForUpdates();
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

  if (!isReady) {
    return (
      <div className="flex h-screen items-center justify-center">
        <div className="text-center">
          <div className="animate-spin size-8 border-4 border-info border-t-transparent rounded-full mx-auto" />
          <p className="text-sm text-muted-foreground mt-4">{t("Loading...")}</p>
        </div>
      </div>
    );
  }

  // Show PKI setup dialog if needed (blocks until PKI is ready)
  if (pkiStatus && !pkiReady) {
    return <PkiSetupDialog status={pkiStatus} onComplete={() => setPkiReady(true)} />;
  }

  return <>{children}</>;
}
