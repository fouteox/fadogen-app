import type { ReactElement } from "react";
import { render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createInstance, type i18n as I18n } from "i18next";
import { I18nextProvider } from "react-i18next";
import en from "@/i18n/locales/en/translation.json";
import fr from "@/i18n/locales/fr/translation.json";

/** A translator over the app's real catalogues, so a test reads what ships. */
export async function testI18n(language = "en"): Promise<I18n> {
  const i18n = createInstance();
  await i18n.init({
    lng: language,
    fallbackLng: "en",
    keySeparator: false,
    nsSeparator: false,
    // As the app sets it: React escapes what it renders.
    interpolation: { escapeValue: false },
    resources: { en: { translation: en }, fr: { translation: fr } },
  });
  return i18n;
}

/**
 * A query client for a MOUNTED tree: its data is seeded and kept fresh by
 * `staleTime: Infinity`, so the first paint needs no fetch, and its
 * observers stay active. A query cut by `enabled: false` stops following
 * the cache, and a later write would never reach the tree.
 */
export function testQueryClient(): QueryClient {
  return new QueryClient({ defaultOptions: { queries: { staleTime: Infinity, retry: false } } });
}

/**
 * Renders `ui` under the providers every screen of the app runs beneath.
 * `rerender` re-wraps a NEW element each time, which is what makes it
 * re-render at all: React bails out on an element it is handed twice.
 */
export async function renderWithProviders(
  ui: ReactElement,
  { language = "en", client = testQueryClient() }: { language?: string; client?: QueryClient } = {},
) {
  const i18n = await testI18n(language);
  const wrap = (element: ReactElement) => (
    <I18nextProvider i18n={i18n}>
      <QueryClientProvider client={client}>{element}</QueryClientProvider>
    </I18nextProvider>
  );
  const { container, rerender } = render(wrap(ui));
  return { container, client, rerender: (next: ReactElement) => rerender(wrap(next)) };
}
