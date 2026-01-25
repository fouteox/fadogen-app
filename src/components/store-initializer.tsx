import i18n from "i18next";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { error as logError } from "@tauri-apps/plugin-log";
import { locale } from "@tauri-apps/plugin-os";
import { hasAgeKey, hasUserBlob, getPkiStatus, type PkiStatus } from "@/lib/api";
import { getLanguageFromLocale } from "@/i18n";
import { useSettingsStore } from "@/stores/settings";
import { useTeamsStore } from "@/stores/teams";
import { useThemeStore } from "@/stores/theme";
import { PkiSetupDialog } from "@/components/pki-setup-dialog";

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
  const hasInitializedTeams = useRef(false);
  const hasCheckedPki = useRef(false);

  const initializeSettings = useSettingsStore((state) => state.initialize);
  const settingsError = useSettingsStore((state) => state.error);
  const settings = useSettingsStore((state) => state.settings);
  const isLoading = useSettingsStore((state) => state.isLoading);

  const initializeTheme = useThemeStore((state) => state.initialize);
  const updateSettings = useSettingsStore((state) => state.updateSettings);

  const initializeTeams = useTeamsStore((state) => state.initialize);

  useEffect(() => {
    initializeSettings();
  }, [initializeSettings]);

  useEffect(() => {
    if (!settings || isLoading) return;

    // Vérification de cohérence (une seule fois au démarrage)
    if (!hasCheckedCoherence.current) {
      hasCheckedCoherence.current = true;

      // Si onboarding complété, vérifier que la clé et le blob existent
      if (settings.onboardingCompleted) {
        Promise.all([hasAgeKey(), hasUserBlob()]).then(
          async ([keyExists, blobExists]) => {
            if (!keyExists || !blobExists) {
              console.warn("Inconsistent state detected: resetting onboarding");
              updateSettings({ onboardingCompleted: false });
            } else {
              await initializeTeams();
              hasInitializedTeams.current = true;
            }
            await initializeLanguage(settings.language);
            initializeTheme(settings.theme);
            setIsReady(true);
          }
        );
        return;
      }
    }

    // Initialiser les teams après l'onboarding (quand onboardingCompleted passe à true)
    if (settings.onboardingCompleted && !hasInitializedTeams.current) {
      hasInitializedTeams.current = true;
      initializeTeams().then(async () => {
        await initializeLanguage(settings.language);
        initializeTheme(settings.theme);
        setIsReady(true);
      });
      return;
    }

    initializeLanguage(settings.language).then(() => {
      initializeTheme(settings.theme);
      setIsReady(true);
    });
  }, [settings, isLoading, initializeTheme, updateSettings, initializeTeams]);

  // Check PKI status after app is ready
  useEffect(() => {
    if (!isReady || hasCheckedPki.current) return;
    hasCheckedPki.current = true;

    getPkiStatus().then((status) => {
      if (status.status === "Ready") {
        setPkiReady(true);
      } else {
        setPkiStatus(status);
      }
    }).catch((err) => {
      logError(`[PKI] Failed to check status: ${err}`);
      setPkiReady(true); // Continue anyway on error
    });
  }, [isReady]);

  if (settingsError) {
    return (
      <div className="flex h-screen items-center justify-center">
        <div className="text-center p-4">
          <h1 className="text-lg font-semibold text-destructive">
            {t("Failed to initialize application")}
          </h1>
          <p className="text-sm text-muted-foreground mt-2">
            {settingsError}
          </p>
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
          <p className="text-sm text-muted-foreground mt-4">
            {t("Loading...")}
          </p>
        </div>
      </div>
    );
  }

  // Show PKI setup dialog if needed (blocks until PKI is ready)
  if (pkiStatus && !pkiReady) {
    return (
      <PkiSetupDialog
        status={pkiStatus}
        onComplete={() => setPkiReady(true)}
      />
    );
  }

  return <>{children}</>;
}
