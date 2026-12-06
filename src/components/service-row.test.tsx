import { afterEach, describe, expect, test } from "bun:test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, screen, waitFor } from "@testing-library/react";
import { I18nextProvider } from "react-i18next";
import { renderToStaticMarkup } from "react-dom/server";
import { useServiceOpsStore } from "@/stores/service-operations";
import { MARIADB, resetServiceOperations } from "@/test/datastore";
import { renderWithProviders, testI18n } from "@/test/render";
import type { ServiceVersionInfo } from "@/types";
import { ServiceRow } from "./service-row";

async function renderService(overrides: Partial<ServiceVersionInfo> = {}, language = "en") {
  const i18n = await testI18n(language);
  // Static markup, so nothing has to reach this tree after the render: a
  // disabled query is safe here, where it would not be under a mounted one.
  const client = new QueryClient({ defaultOptions: { queries: { enabled: false } } });
  const service: ServiceVersionInfo = { ...MARIADB, ...overrides };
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

  test("never grays the update out for a mode", async () => {
    // A database is pilotable whatever the projects run in (ADR 0025):
    // `disabled` sits between the title and the class when the button is
    // grayed out.
    const html = await renderService();
    expect(html).toContain('title="Update" class=');
  });
});

describe("a listed service Homebrew retires", () => {
  test.each([
    ["en", "Deprecated"],
    ["fr", "Dépréciée"],
  ])("is marked deprecated in %s", async (language, label) => {
    const html = await renderService(
      { support: { state: "deprecated", updatesEndOn: "2026-11-30" } },
      language,
    );
    expect(html).toContain(label);
  });

  test.each([
    ["en", "End of life"],
    ["fr", "Fin de vie"],
  ])("is marked at its end of life in %s", async (language, label) => {
    const html = await renderService(
      { support: { state: "ended", since: "2026-11-30" } },
      language,
    );
    expect(html).toContain(label);
  });

  test("is not marked while supported", async () => {
    const html = await renderService({ support: { state: "supported" } });
    expect(html).not.toContain("Deprecated");
    expect(html).not.toContain("End of life");
  });
});

describe("the update of a listed service", () => {
  afterEach(() => {
    resetServiceOperations();
  });

  test("is grayed out while a project is being generated", async () => {
    await renderWithProviders(
      <ServiceRow service={MARIADB} onUpdate={() => {}} onClick={() => {}} />,
    );
    const update = screen.getByTitle("Update");
    expect(update.hasAttribute("disabled")).toBe(false);

    // What the bridge does on `project:generation-state`, outside any
    // event handler of this tree.
    act(() => useServiceOpsStore.getState().setProjectGenerating(true));
    await waitFor(() => expect(update.hasAttribute("disabled")).toBe(true));

    act(() => useServiceOpsStore.getState().setProjectGenerating(false));
    await waitFor(() => expect(update.hasAttribute("disabled")).toBe(false));
  });
});
