import i18n from "i18next";
import { type NetworkMode, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { enable, disable } from "@tauri-apps/plugin-autostart";
import * as api from "@/lib/api";
import { settingsKeys, autostartKeys } from "@/lib/query-keys";
import { settingsQueries } from "@/lib/queries/settings";
import { updateTrayMenu } from "@/lib/tray";
import type { Language, Settings, SettingsUpdate } from "@/types";
import { DEV_MODE, THEME } from "@/types";

const defaultSettings: Settings = {
  onboardingCompleted: false,
  phpDefaultVersion: "8.4",
  theme: THEME.SYSTEM,
  userName: null,
  language: null,
  lastProjectMode: DEV_MODE.NATIVE,
  preferredIde: null,
  minimizeOnStartup: false,
  autostart: false,
  pkiCompleted: false,
  acmeEmail: null,
  modeDataNoticeAcknowledged: false,
};

export function useSettings() {
  return useQuery({
    ...settingsQueries.get(),
    placeholderData: defaultSettings,
  });
}

export function useUpdateSettings(options: { networkMode?: NetworkMode } = {}) {
  const queryClient = useQueryClient();

  return useMutation({
    ...options,
    mutationFn: (updates: SettingsUpdate) => api.updateSettings(updates),
    onMutate: async (updates) => {
      await queryClient.cancelQueries({ queryKey: settingsKeys.all });
      const previous = queryClient.getQueryData<Settings>(settingsKeys.all);
      // Optimistically completing onboarding would unmount the recovery form
      // before a failed write can be retried.
      if (previous && !updates.onboardingCompleted) {
        queryClient.setQueryData(settingsKeys.all, { ...previous, ...updates });
      }
      return { previous };
    },
    onError: (_err, _updates, context) => {
      if (context?.previous) {
        queryClient.setQueryData(settingsKeys.all, context.previous);
      }
    },
    onSuccess: (confirmed) => {
      queryClient.setQueryData(settingsKeys.all, confirmed);
    },
  });
}

export function useSetLanguage() {
  const updateSettings = useUpdateSettings();

  return useMutation({
    mutationFn: async (language: Language) => {
      await updateSettings.mutateAsync({ language });
      await i18n.changeLanguage(language);
      await updateTrayMenu();
    },
  });
}

export function useToggleAutostart() {
  const queryClient = useQueryClient();
  const updateSettings = useUpdateSettings();

  return useMutation({
    mutationFn: async (enabled: boolean) => {
      await (enabled ? enable() : disable());
      await updateSettings.mutateAsync({ autostart: enabled });
    },
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: autostartKeys.all });
    },
  });
}
