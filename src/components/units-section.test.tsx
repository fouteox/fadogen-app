import { describe, expect, test } from "bun:test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createInstance } from "i18next";
import { I18nextProvider } from "react-i18next";
import { renderToStaticMarkup } from "react-dom/server";
import type { UnitRole, UnitStatus } from "@/types";
import en from "@/i18n/locales/en/translation.json";
import fr from "@/i18n/locales/fr/translation.json";
import { UnitsSection } from "./units-section";

/** A Unit of the static catalog: it belongs to no project. */
function catalogUnit(name: string, overrides: Partial<UnitStatus> = {}): UnitStatus {
  return { name, active: true, desiredActive: true, project: null, ...overrides };
}

/** One observed Unit of a project. */
function projectUnit(
  name: string,
  role: UnitRole,
  overrides: Partial<UnitStatus> = {},
): UnitStatus {
  return {
    name,
    active: true,
    desiredActive: true,
    project: { identity: "a1b2c3d4", role },
    ...overrides,
  };
}

async function renderSection(units: UnitStatus[] | null, language = "en") {
  const i18n = createInstance();
  await i18n.init({
    lng: language,
    fallbackLng: "en",
    keySeparator: false,
    nsSeparator: false,
    resources: { en: { translation: en }, fr: { translation: fr } },
  });
  const client = new QueryClient({ defaultOptions: { queries: { enabled: false } } });
  try {
    return renderToStaticMarkup(
      <I18nextProvider i18n={i18n}>
        <QueryClientProvider client={client}>
          <UnitsSection units={units} onReconcile={() => {}} isReconciling={false} />
        </QueryClientProvider>
      </I18nextProvider>,
    );
  } finally {
    client.clear();
  }
}

/** The cards of the section, in order, by the Unit name each shows. */
function cards(html: string): string[] {
  return [...html.matchAll(/class="font-medium text-sm">([^<]*)</g)].map(([, name]) => name);
}

describe("the Units the dashboard shows", () => {
  test("keeps Fadogen's own and sends every project's to its page", async () => {
    // After ADR 0025 the catalog is the `fadogen` network alone; a pod and
    // its members belong to the project's page (issue #139).
    const html = await renderSection([
      catalogUnit("fadogen-network.service"),
      projectUnit("fadogen-app-pod.service", "pod"),
      projectUnit("fadogen-app-php.service", "php"),
    ]);
    expect(cards(html)).toEqual(["fadogen-network"]);
    expect(html).not.toContain("fadogen-app");
  });

  test("keeps the reconcile action when the Machine observes nothing", async () => {
    // The retry the banner asks for lives here (ADR 0025), and a stopped
    // Machine is exactly when the developer reaches for it.
    const html = await renderSection(null);
    expect(cards(html)).toEqual([]);
    expect(html).toContain("Reconcile the containers");
  });

  test.each([
    ["en", "Reconcile the containers"],
    ["fr", "Réconcilier les conteneurs"],
  ])("names its action in %s", async (language, expected) => {
    expect(await renderSection([], language)).toContain(expected);
  });
});

describe("how the dashboard paints the catalog", () => {
  test("a running Unit pulses", async () => {
    const html = await renderSection([catalogUnit("fadogen-network.service")]);
    expect(html).toContain("animate-pulse-indicator");
    expect(html).toContain("Active");
  });

  test("nothing switches the catalog off, so an inactive Unit is a failure", async () => {
    const html = await renderSection([catalogUnit("fadogen-network.service", { active: false })]);
    expect(html).toContain("bg-destructive");
    expect(html).toContain("Inactive");
  });
});
