import { afterEach, describe, expect, test } from "bun:test";
import { fireEvent, screen } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { modeKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { catalogUnit, projectUnit } from "@/test/units";
import type { UnitStatus } from "@/types";
import { UnitsSection } from "./units-section";

afterEach(() => {
  clearMocks();
});

/**
 * The section as the dashboard mounts it: the journals seeded where the
 * hook reads them, under a mocked backend that answers no command.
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
  mockCommands();
  const client = testQueryClient();
  for (const observed of units ?? []) {
    client.setQueryData(modeKeys.unitLogs(observed.name), logs);
  }
  const section = (shown: UnitStatus[] | null) => (
    <UnitsSection units={shown} onReconcile={onReconcile} isReconciling={false} />
  );
  const { container, rerender } = await renderWithProviders(section(units), { language, client });
  /** What a poll does: the dashboard hands the section a new observation. */
  const observe = (next: UnitStatus[] | null) => rerender(section(next));
  return { container, observe };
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
    expect(container.querySelectorAll('[data-tone="active"]')).toHaveLength(1);
    expect(screen.getByText("Active")).toBeTruthy();
  });

  test("nothing switches the catalog off, so an inactive Unit is a failure", async () => {
    const { container } = await renderSection({
      units: [catalogUnit("fadogen-network.service", { active: false })],
    });
    expect(container.querySelectorAll('[data-tone="failed"]')).toHaveLength(1);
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

  test("an open journal closes when its Unit stops being observed", async () => {
    // The Machine stops under an open panel: the cards go, and the panel
    // must go with them instead of polling a journal nothing can read.
    const { observe } = await renderSection({ units: [catalogUnit("fadogen-network.service")] });
    fireEvent.click(screen.getByRole("button", { name: "Logs" }));
    expect(screen.getByRole("heading", { name: "fadogen-network Logs" })).toBeTruthy();

    observe(null);

    expect(screen.queryByRole("heading", { name: "fadogen-network Logs" })).toBeNull();
  });
});
