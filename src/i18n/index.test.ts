import { expect, test } from "bun:test";
import i18n from "./index";

test("the document follows the resolved language, including fallback and regional locales", async () => {
  const initial = i18n.language;
  try {
    for (const [locale, expected] of [
      ["fr", "fr"],
      ["en", "en"],
      ["fr-CA", "fr"],
      ["de", "en"],
    ]) {
      await i18n.changeLanguage(locale);
      expect(document.documentElement.lang).toBe(expected);
    }
  } finally {
    await i18n.changeLanguage(initial);
  }
});
