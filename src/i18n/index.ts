import i18n from "i18next";
import { initReactI18next } from "react-i18next";

import en from "./locales/en.json";
import fr from "./locales/fr.json";

export const supportedLanguages = ["en", "fr"] as const;
export type Language = (typeof supportedLanguages)[number];

export const languageLabels: Record<Language, string> = {
  en: "English",
  fr: "Français",
};

export function isValidLanguage(lang: string): lang is Language {
  return supportedLanguages.includes(lang as Language);
}

export function getLanguageFromLocale(locale: string | null): Language {
  if (!locale) return "en";
  const lang = locale.split("-")[0].toLowerCase();
  return isValidLanguage(lang) ? lang : "en";
}

i18n.use(initReactI18next).init({
  resources: {
    en: { translation: en },
    fr: { translation: fr },
  },
  lng: "en",
  fallbackLng: "en",
  interpolation: {
    escapeValue: false,
  },
});

export default i18n;
