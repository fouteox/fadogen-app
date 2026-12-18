import i18n from "i18next";
import { initReactI18next } from "react-i18next";

import en from "./locales/en/translation.json";
import fr from "./locales/fr/translation.json";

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
  // Keys are full sentences that may contain "." and ":"; disable separators
  // so they are looked up as flat literal keys instead of being split.
  keySeparator: false,
  nsSeparator: false,
  interpolation: {
    escapeValue: false,
  },
});

function syncDocumentLanguage() {
  if (typeof document !== "undefined")
    document.documentElement.lang = i18n.resolvedLanguage ?? "en";
}

syncDocumentLanguage();
i18n.on("languageChanged", syncDocumentLanguage);
import.meta.hot?.dispose(() => i18n.off("languageChanged", syncDocumentLanguage));

export default i18n;
