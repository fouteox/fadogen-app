import { afterEach, describe, expect, test } from "bun:test";
import { fireEvent, render, screen } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createInstance } from "i18next";
import { I18nextProvider } from "react-i18next";
import { modeKeys } from "@/lib/query-keys";
import type { UnitRole, UnitStatus } from "@/types";
import en from "@/i18n/locales/en/translation.json";
import fr from "@/i18n/locales/fr/translation.json";
import { UnitsSection } from "./units-section";

afterEach(() => {
  clearMocks();
});

/** A Unit of the static catalog: it belongs to no project. */
function catalogUnit(name: string, overrides: Partial<UnitStatus> = {}): UnitStatus {
  return { name, active: true, desiredActive: true, project: null, ...overrides };
}

/** One observed Unit of a project, which belongs on that project's page. */
function projectUnit(name: string, role: UnitRole): UnitStatus {
  return { name, active: true, desiredActive: true, project: { identity: "a1b2c3d4", role } };
}

/**
 * The section as the dashboard mounts it: the journals are seeded into the
 * query cache and `staleTime: Infinity` keeps them fresh, so nothing is
 * fetched, and the mocked IPC answers anything that still would.
 */
async function renderSection({
  units,
  language = "en",
  logs = [],
  onReconcile = () => {},
}: {
  units: UnitStatus[] | null;
  language?: string;
  logs?: string[];
  onReconcile?: () => void;
}) {
  mockIPC(() => null);
  const i18n = createInstance();
  await i18n.init({
    lng: language,
    fallbackLng: "en",
    keySeparator: false,
    nsSeparator: false,
    resources: { en: { translation: en }, fr: { translation: fr } },
  });
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity, retry: false } },
  });
  for (const observed of units ?? []) {
    client.setQueryData(modeKeys.unitLogs(observed.name), logs);
  }
  const { container } = render(
    <I18nextProvider i18n={i18n}>
      <QueryClientProvider client={client}>
        <UnitsSection units={units} onReconcile={onReconcile} isReconciling={false} />
      </QueryClientProvider>
    </I18nextProvider>,
  );
  return { container };
}

describe("the Units the dashboard shows", () => {
  test("keeps Fadogen's own and sends every project's to its page", async () => {
    // After ADR 0025 the catalog is the `fadogen` network alone; a pod and
    // its members belong to the project's page (issue #139).
    await renderSection({
      units: [
        catalogUnit("fadogen-network.service"),
        projectUnit("fadogen-app-pod.service", "pod"),
        projectUnit("fadogen-app-php.service", "php"),
      ],
    });
    expect(screen.getByText("fadogen-network")).toBeTruthy();
    expect(screen.queryByText("fadogen-app-pod")).toBeNull();
    expect(screen.queryByText("fadogen-app-php")).toBeNull();
    // One card, so one journal to reach.
    expect(screen.getAllByRole("button", { name: "Logs" })).toHaveLength(1);
  });

  test("keeps the reconcile action when the Machine observes nothing", async () => {
    // The retry the banner asks for lives here (ADR 0025), and a stopped
    // Machine is exactly when the developer reaches for it.
    await renderSection({ units: null });
    expect(screen.queryByRole("button", { name: "Logs" })).toBeNull();
    expect(screen.getByRole("button", { name: "Reconcile the containers" })).toBeTruthy();
  });

  test.each([
    ["en", "Reconcile the containers"],
    ["fr", "Réconcilier les conteneurs"],
  ])("names its action in %s", async (language, expected) => {
    await renderSection({ units: [], language });
    expect(screen.getByRole("button", { name: expected })).toBeTruthy();
  });

  test("a click replays the launch reconciliation", async () => {
    let replays = 0;
    await renderSection({ units: [], onReconcile: () => (replays += 1) });

    fireEvent.click(screen.getByRole("button", { name: "Reconcile the containers" }));

    expect(replays).toBe(1);
  });
});

describe("how the dashboard paints the catalog", () => {
  test("a running Unit pulses", async () => {
    const { container } = await renderSection({ units: [catalogUnit("fadogen-network.service")] });
    expect(container.querySelectorAll(".animate-pulse-indicator")).toHaveLength(1);
    expect(screen.getByText("Active")).toBeTruthy();
  });

  test("nothing switches the catalog off, so an inactive Unit is a failure", async () => {
    const { container } = await renderSection({
      units: [catalogUnit("fadogen-network.service", { active: false })],
    });
    expect(container.querySelectorAll(".bg-destructive")).toHaveLength(1);
    expect(screen.getByText("Inactive")).toBeTruthy();
  });
});

describe("opening a journal from the dashboard", () => {
  test("a click opens that Unit's journal", async () => {
    await renderSection({
      units: [catalogUnit("fadogen-network.service")],
      logs: ["a network line"],
    });

    fireEvent.click(screen.getByRole("button", { name: "Logs" }));

    expect(screen.getByRole("heading", { name: "fadogen-network Logs" })).toBeTruthy();
    expect(screen.getByText("a network line")).toBeTruthy();
  });

  test("clicking the open one closes it", async () => {
    await renderSection({ units: [catalogUnit("fadogen-network.service")] });
    const logs = screen.getByRole("button", { name: "Logs" });

    fireEvent.click(logs);
    expect(screen.getByRole("heading", { name: "fadogen-network Logs" })).toBeTruthy();
    fireEvent.click(logs);

    expect(screen.queryByRole("heading", { name: "fadogen-network Logs" })).toBeNull();
  });
});
