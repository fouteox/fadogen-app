import { describe, expect, test } from "bun:test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createInstance } from "i18next";
import { I18nextProvider } from "react-i18next";
import { renderToStaticMarkup } from "react-dom/server";
import { DEV_MODE, type DevMode, type ModeStatus, type ServiceVersionInfo } from "@/types";
import { modeKeys } from "@/lib/query-keys";
import en from "@/i18n/locales/en/translation.json";
import fr from "@/i18n/locales/fr/translation.json";
import { ServiceRow } from "./service-row";

function modeStatus(currentMode: DevMode): ModeStatus {
  return {
    currentMode,
    podman: {
      installed: true,
      version: "6.0.2",
      minimumVersion: "6.0",
      platformSupported: true,
      probeError: null,
      unavailableReason: null,
    },
    machine: null,
    units: null,
    caddyRunning: true,
    startupReconciliationError: null,
    imagePullProgress: null,
  };
}

async function renderService(
  overrides: Partial<ServiceVersionInfo> = {},
  language = "en",
  currentMode: DevMode = DEV_MODE.NATIVE,
) {
  const i18n = createInstance();
  await i18n.init({
    lng: language,
    fallbackLng: "en",
    keySeparator: false,
    nsSeparator: false,
    resources: { en: { translation: en }, fr: { translation: fr } },
  });
  const client = new QueryClient({ defaultOptions: { queries: { enabled: false } } });
  client.setQueryData(modeKeys.status(), modeStatus(currentMode));
  const service: ServiceVersionInfo = {
    id: "mariadb-11",
    serviceType: "mariadb",
    category: "database",
    displayName: "MariaDB",
    major: "11",
    minor: "11.3.5",
    latestMinor: "11.3.5",
    updateAvailable: true,
    port: 3306,
    autoStart: true,
    status: "stopped",
    installedAt: "",
    ...overrides,
  };
  try {
    return renderToStaticMarkup(
      <I18nextProvider i18n={i18n}>
        <QueryClientProvider client={client}>
          <ServiceRow service={service} onUpdate={() => {}} onClick={() => {}} />
        </QueryClientProvider>
      </I18nextProvider>,
    );
  } finally {
    client.clear();
  }
}

describe("datastore package updates", () => {
  test.each([
    ["en", "Package update available", "Update"],
    ["fr", "Mise à jour du paquet disponible", "Mettre à jour"],
  ])("explains a same-version update in %s", async (language, label, action) => {
    const html = await renderService({}, language);
    expect(html).toContain(label);
    expect(html).toContain(`title="${action}"`);
    expect(html).not.toContain("11.3.5 → 11.3.5");
  });

  test("shows the version change for a newer upstream release", async () => {
    const html = await renderService({ latestMinor: "11.3.6" });
    expect(html).toContain("11.3.5 → 11.3.6");
    expect(html).not.toContain("Package update available");
    expect(html).toContain('title="Update"');
  });

  test("offers no action when the installed package is current", async () => {
    const html = await renderService({ updateAvailable: false });
    expect(html).not.toContain("Package update available");
    expect(html).not.toContain('title="Update"');
  });

  test("keeps the update offered in Container mode", async () => {
    const html = await renderService({}, "en", DEV_MODE.CONTAINER);
    // A database is pilotable in either mode (ADR 0025): `disabled` sits
    // between the title and the class when the button is grayed out.
    expect(html).toContain('title="Update" class=');
  });
});
