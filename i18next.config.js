export default {
  locales: ["en", "fr"],
  extract: {
    input: ["src/**/*.{ts,tsx}"],
    output: "src/i18n/locales/{{language}}.json",
    primaryLanguage: "en",
    secondaryLanguages: ["fr"],
    defaultNS: false,
    keySeparator: false,
    nsSeparator: false,
    pluralSeparator: "_",
    contextSeparator: "_",
    sort: true,
    indentation: 2,
    // en: use key as value. fr: empty string (will be detected as missing by status)
    defaultValue: (key, _ns, lang) => (lang === "en" ? key : ""),
    removeUnusedKeys: true,
  },
};
