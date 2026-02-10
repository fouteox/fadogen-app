import i18n from "i18next";
import { create } from "zustand";
import { getSettings, updateSettings as apiUpdateSettings } from "@/lib/api";
import { updateTrayMenu } from "@/lib/tray";
import { getErrorMessage } from "@/lib/utils";
import { THEME, type Language, type Settings, type SettingsUpdate } from "@/types";

interface SettingsState {
  settings: Settings | null;
  isLoading: boolean;
  error: string | null;

  initialize: () => Promise<void>;
  updateSettings: (updates: SettingsUpdate) => Promise<void>;
  setLanguage: (language: Language) => Promise<void>;
}

const defaultSettings: Settings = {
  onboardingCompleted: false,
  phpDefaultVersion: "8.4",
  theme: THEME.SYSTEM,
  sidebarExpanded: true,
  userName: null,
  language: null,
  preferredIde: null,
  minimizeOnStartup: false,
  autostart: false,
};

export const useSettingsStore = create<SettingsState>()((set, get) => ({
  settings: null,
  isLoading: true,
  error: null,

  initialize: async () => {
    try {
      set({ isLoading: true, error: null });
      const settings = await getSettings();
      set({ settings, isLoading: false });
    } catch (error) {
      console.error("Failed to load settings:", error);
      set({
        settings: defaultSettings,
        isLoading: false,
        error: getErrorMessage(error, i18n.t("Failed to load {{resource}}", { resource: i18n.t("the settings") })),
      });
    }
  },

  updateSettings: async (updates: SettingsUpdate) => {
    const previousSettings = get().settings;
    if (!previousSettings) return;

    // Optimistic update
    const optimisticSettings = { ...previousSettings, ...updates };
    set({ settings: optimisticSettings });

    try {
      const confirmedSettings = await apiUpdateSettings(updates);
      set({ settings: confirmedSettings });
    } catch (error) {
      console.error("Failed to update settings:", error);
      set({ settings: previousSettings });
      throw error;
    }
  },

  setLanguage: async (language: Language) => {
    await i18n.changeLanguage(language);
    await get().updateSettings({ language });
    await updateTrayMenu();
  },
}));
