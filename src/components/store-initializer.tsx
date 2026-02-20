import i18n from "i18next";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { error as logError, warn } from "@tauri-apps/plugin-log";
import { locale } from "@tauri-apps/plugin-os";
import {
  hasAgeKey,
  hasUserBlob,
  getPkiStatus,
  postOnboardingInit,
  type PkiStatus,
} from "@/lib/api";
import { getLanguageFromLocale } from "@/i18n";
import { updateTrayMenu } from "@/lib/tray";
import { useUpdaterStore } from "@/stores/updater";
import { useDatastoreStore } from "@/stores/datastore";
import { useJsStore } from "@/stores/js";
import { useModeStore } from "@/stores/mode";
import { usePhpStore } from "@/stores/php";
import { useProfileStore } from "@/stores/profile";
import { useProjectsStore } from "@/stores/projects";
import { useSettingsStore } from "@/stores/settings";
import { useTeamsStore } from "@/stores/teams";
import { useThemeStore } from "@/stores/theme";
import { useTunnelStore } from "@/stores/tunnel";
import { useWatchedDirectoriesStore } from "@/stores/watched-directories";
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

  const initializeSettings = useSettingsStore((state) => state.initialize);
  const settingsError = useSettingsStore((state) => state.error);
  const settings = useSettingsStore((state) => state.settings);
  const isLoading = useSettingsStore((state) => state.isLoading);

  const initializeTheme = useThemeStore((state) => state.initialize);
  const updateSettings = useSettingsStore((state) => state.updateSettings);

  const initializeTeams = useTeamsStore((state) => state.initialize);
  const initializeDatastore = useDatastoreStore((state) => state.initialize);
  const initializePhp = usePhpStore((state) => state.initialize);
  const initializeJs = useJsStore((state) => state.initialize);
  const initializeMode = useModeStore((state) => state.initialize);
  const initializeProfile = useProfileStore((state) => state.initialize);
  const initializeProjects = useProjectsStore((state) => state.initialize);
  const initializeTunnel = useTunnelStore((state) => state.initialize);
  const initializeWatchedDirectories = useWatchedDirectoriesStore((state) => state.initialize);
  const checkForUpdates = useUpdaterStore((state) => state.checkForUpdates);

  const initializeAllStores = async (): Promise<void> => {
    await Promise.all([
      initializeTeams(),
      initializeDatastore(),
      initializePhp(),
      initializeJs(),
      initializeMode(),
      initializeProfile(),
      initializeProjects(),
      initializeTunnel(),
      initializeWatchedDirectories(),
    ]);
  };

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
    initializeSettings();
  }, [initializeSettings]);

  useEffect(() => {
    if (!settings || isLoading) return;

    const initialize = async () => {
      // Coherence check: run once at startup when onboarding is already completed
      if (!hasCheckedCoherence.current && settings.onboardingCompleted) {
        hasCheckedCoherence.current = true;
        const [keyExists, blobExists] = await Promise.all([hasAgeKey(), hasUserBlob()]);

        if (!keyExists || !blobExists) {
          void warn("Inconsistent state detected: resetting onboarding");
          updateSettings({ onboardingCompleted: false });
          await finalizeInitialization(settings.language, settings.theme);
          return;
        }
      }

      // Capture the initial onboarding state (before it can change mid-session)
      if (wasOnboardingComplete.current === null) {
        wasOnboardingComplete.current = settings.onboardingCompleted;
      }

      // Initialize stores when onboarding is completed (either at startup or after completion)
      if (settings.onboardingCompleted && !hasInitializedStores.current) {
        hasInitializedStores.current = true;
        try {
          await initializeAllStores();
        } catch (err) {
          void logError(`Store initialization failed: ${err}`);
        }

        // Trigger backend services only if onboarding just completed (not on subsequent launches)
        if (!wasOnboardingComplete.current) {
          void postOnboardingInit();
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
  }, [
    settings,
    isLoading,
    isReady,
    initializeTheme,
    updateSettings,
    initializeTeams,
    initializeDatastore,
    initializePhp,
    initializeJs,
    initializeTunnel,
  ]);

  // Check PKI status after app is ready (skip if already completed once)
  useEffect(() => {
    if (!isReady || hasCheckedPki.current) return;
    hasCheckedPki.current = true;

    if (settings?.pkiCompleted) {
      setPkiReady(true);
      return;
    }

    getPkiStatus()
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
          <p className="text-sm text-muted-foreground mt-2">{settingsError}</p>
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
