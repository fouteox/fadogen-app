import { afterEach, describe, expect, test } from "bun:test";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createInstance } from "i18next";
import { I18nextProvider } from "react-i18next";
import { modeKeys } from "@/lib/query-keys";
import { DEV_MODE, type DevMode, type ModeStatus, type UnitRole, type UnitStatus } from "@/types";
import en from "@/i18n/locales/en/translation.json";
import fr from "@/i18n/locales/fr/translation.json";
import { ProjectContainerSection } from "./project-container-section";

const PROJECT_ID = "11112222-3333-4444-5555-666677778888";
const IDENTITY = "a1b2c3d4";

afterEach(() => {
  // The mock runtime is global: left standing, it would answer the next
  // test's commands (Tauri's own caution).
  clearMocks();
});

/** One observed Unit of `identity`, active and meant to be. */
function unit(
  name: string,
  role: UnitRole,
  identity = IDENTITY,
  overrides: Partial<UnitStatus> = {},
): UnitStatus {
  return { name, active: true, desiredActive: true, project: { identity, role }, ...overrides };
}

/** The pod, PHP, database and cache of one project, as the backend orders them. */
function fullProject(): UnitStatus[] {
  return [
    unit("fadogen-app-pod.service", "pod"),
    unit("fadogen-app-php.service", "php"),
    unit("fadogen-app-db.service", "database"),
    unit("fadogen-app-cache.service", "cache"),
  ];
}

/** A mode status whose observation is exactly `units`. */
function status(units: UnitStatus[] | null): ModeStatus {
  return {
    hasContainerProjects: true,
    podman: {
      installed: true,
      version: "6.0.2",
      minimumVersion: "5.4",
      platformSupported: true,
      probeError: null,
      unavailableReason: null,
    },
    machine: units === null ? "stopped" : "running",
    units,
    caddyRunning: true,
    startupReconciliationError: null,
    imagePullProgress: null,
  };
}

/**
 * The section as the page mounts it. The observation, the recorded state and
 * the journals are seeded into the query cache, where the hooks read them,
 * and `staleTime: Infinity` keeps that first paint synchronous: seeded data
 * is fresh, so nothing is fetched on mount. The observers stay ACTIVE
 * though — a disabled query does not follow the cache, so a later write
 * would never reach the tree.
 *
 * A mocked IPC is installed under all of it: every command the section could
 * send is answered here, and none can reach a backend (Tauri's own guidance
 * for testing a frontend).
 */
async function renderSection({
  units = null,
  recorded = { switchedOn: true, identity: IDENTITY },
  mode = DEV_MODE.CONTAINER,
  language = "en",
  logs = [],
  stateFailure = null,
}: {
  units?: UnitStatus[] | null;
  recorded?: { switchedOn: boolean; identity: string } | null;
  mode?: DevMode;
  language?: string;
  logs?: string[];
  stateFailure?: { kind: string; message: string; args: Record<string, never> } | null;
} = {}) {
  const commands: { cmd: string; args: unknown }[] = [];
  mockIPC((cmd, args) => {
    commands.push({ cmd, args });
    switch (cmd) {
      case "get_mode_status":
        return status(units);
      case "get_project_container_state":
        // A thrown plain object is what a failing command answers: the
        // generated wrapper rethrows only real `Error`s, everything else
        // comes back as the typed error the UI reads.
        if (stateFailure !== null) throw stateFailure;
        return recorded;
      case "get_unit_logs":
        return logs;
      default:
        return null;
    }
  });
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
  client.setQueryData(modeKeys.status(), status(units));
  // Not seeded when the read is meant to fail: the query then runs against
  // the mock and lands in its error state, as it does on an unreadable copy.
  if (stateFailure === null) {
    client.setQueryData(modeKeys.projectContainerState(PROJECT_ID), recorded);
  }
  for (const observed of units ?? []) {
    client.setQueryData(modeKeys.unitLogs(observed.name), logs);
  }
  const { container } = render(
    <I18nextProvider i18n={i18n}>
      <QueryClientProvider client={client}>
        <ProjectContainerSection projectId={PROJECT_ID} mode={mode} octane={false} />
      </QueryClientProvider>
    </I18nextProvider>,
  );
  /** What a poll does under a mounted section: a new observation lands in
   *  the cache and its subscribers follow. */
  const observe = (next: UnitStatus[] | null) =>
    client.setQueryData(modeKeys.status(), status(next));
  return { container, observe, commands };
}

/** The log buttons of the section, in row order: pod first, then members. */
function logButtons(): HTMLButtonElement[] {
  return screen.getAllByRole("button", { name: "Logs" }) as HTMLButtonElement[];
}

describe("the Units a project's page lists", () => {
  test.each([
    ["en", ["PHP", "Database", "Cache"]],
    ["fr", ["PHP", "Base de données", "Cache"]],
  ])("names the pod's members in %s, in order", async (language, expected) => {
    const { container } = await renderSection({ units: fullProject(), language });
    const text = container.textContent ?? "";
    const positions = expected.map((label) => text.indexOf(label));
    expect(positions.every((at) => at >= 0)).toBe(true);
    expect(positions).toEqual([...positions].sort((a, b) => a - b));
  });

  test("lists PHP alone for a project with neither database nor cache", async () => {
    await renderSection({ units: fullProject().slice(0, 2) });
    expect(screen.getByText("PHP")).toBeTruthy();
    expect(screen.queryByText("Database")).toBeNull();
    expect(screen.queryByText("Cache")).toBeNull();
  });

  test("shows no member of another project", async () => {
    await renderSection({
      units: [
        unit("fadogen-app-pod.service", "pod"),
        unit("fadogen-other-pod.service", "pod", "e5f6a7b8"),
        unit("fadogen-other-php.service", "php", "e5f6a7b8"),
      ],
    });
    expect(screen.queryByText("PHP")).toBeNull();
    // The pod row alone, so its own log button alone.
    expect(logButtons()).toHaveLength(1);
  });

  test("keeps the pod row and its switch while the Machine observes nothing", async () => {
    // A stopped Machine takes the states away, never the control: the
    // developer can still switch the project off.
    await renderSection({ units: null });
    expect(screen.getByText("Pod")).toBeTruthy();
    expect(screen.queryByText("PHP")).toBeNull();
    const state = screen.getAllByRole("switch")[0];
    expect(state?.getAttribute("aria-checked")).toBe("true");
    // The contrast the disabled case below reads: an offered switch carries
    // no `data-disabled` at all.
    expect(state?.getAttribute("data-disabled")).toBeNull();
  });

  test("a native project has no container section at all", async () => {
    // The pod belongs to a container project alone (ADR 0025).
    const { container } = await renderSection({ units: fullProject(), mode: DEV_MODE.NATIVE });
    expect(container.innerHTML).toBe("");
  });
});

describe("how a project's page paints its Units", () => {
  test("a member that failed under a running pod is destructive", async () => {
    const { container } = await renderSection({
      units: [
        unit("fadogen-app-pod.service", "pod"),
        unit("fadogen-app-php.service", "php", IDENTITY, { active: false }),
      ],
    });
    expect(container.querySelectorAll(".bg-destructive")).toHaveLength(1);
    expect(screen.getByText("Inactive")).toBeTruthy();
  });

  test("a pod switched off on purpose, and its members, stay neutral", async () => {
    // The desired state is what tells a deliberate off from a failure: a
    // switched-off project must not read as three red dots (review of
    // PR #63).
    const off = { active: false, desiredActive: false };
    const { container } = await renderSection({
      units: [
        unit("fadogen-app-pod.service", "pod", IDENTITY, off),
        unit("fadogen-app-php.service", "php", IDENTITY, off),
        unit("fadogen-app-cache.service", "cache", IDENTITY, off),
      ],
      recorded: { switchedOn: false, identity: IDENTITY },
    });
    expect(container.querySelectorAll(".bg-destructive")).toHaveLength(0);
    expect(container.querySelectorAll(".bg-muted-foreground\\/50")).toHaveLength(3);
  });

  test("a running Unit pulses", async () => {
    const { container } = await renderSection({ units: [unit("fadogen-app-pod.service", "pod")] });
    expect(container.querySelectorAll(".animate-pulse-indicator")).toHaveLength(1);
  });
});

describe("opening a journal from a project's page", () => {
  test("a click on a member opens that member's journal", async () => {
    await renderSection({ units: fullProject(), logs: ["a php line"] });

    fireEvent.click(logButtons()[1]!);

    expect(screen.getByRole("heading", { name: "fadogen-app-php Logs" })).toBeTruthy();
    expect(screen.getByText("a php line")).toBeTruthy();
  });

  test("a click on the pod opens the pod's journal", async () => {
    await renderSection({ units: fullProject() });

    fireEvent.click(logButtons()[0]!);

    expect(screen.getByRole("heading", { name: "fadogen-app-pod Logs" })).toBeTruthy();
  });

  test("clicking the open one closes it", async () => {
    await renderSection({ units: fullProject() });

    fireEvent.click(logButtons()[2]!);
    expect(screen.getByRole("heading", { name: "fadogen-app-db Logs" })).toBeTruthy();
    fireEvent.click(logButtons()[2]!);

    expect(screen.queryByRole("heading", { name: "fadogen-app-db Logs" })).toBeNull();
  });

  test("a click on another row replaces the open journal", async () => {
    // One panel at a time: two journals open at once would double the page.
    await renderSection({ units: fullProject() });

    fireEvent.click(logButtons()[1]!);
    fireEvent.click(logButtons()[3]!);

    expect(screen.queryByRole("heading", { name: "fadogen-app-php Logs" })).toBeNull();
    expect(screen.getByRole("heading", { name: "fadogen-app-cache Logs" })).toBeTruthy();
  });

  test("an open journal closes when its Unit stops being observed", async () => {
    // The Machine stops under an open panel: the rows go, and the panel must
    // go with them instead of turning into a read error.
    const { observe } = await renderSection({ units: fullProject() });
    fireEvent.click(logButtons()[1]!);
    expect(screen.getByRole("heading", { name: "fadogen-app-php Logs" })).toBeTruthy();

    observe(null);

    await waitFor(() =>
      expect(screen.queryByRole("heading", { name: "fadogen-app-php Logs" })).toBeNull(),
    );
    expect(logButtons()[0]!.disabled).toBe(true);
  });

  test("offers no journal while nothing is observed", async () => {
    await renderSection({ units: null });
    expect(logButtons()[0]!.disabled).toBe(true);
  });

  test("offers no journal to a project that never deposited", async () => {
    // Including a reference copy pinned to a deleted project's identity:
    // the ghost's journal belongs to the ghost (review of PR #63).
    await renderSection({
      units: [unit("fadogen-app-pod.service", "pod", "deadbeef")],
      recorded: null,
    });
    expect(logButtons()[0]!.disabled).toBe(true);
  });
});

describe("switching the project's pod", () => {
  test("a click asks the backend to switch this project off", async () => {
    const { commands } = await renderSection({ units: fullProject() });

    fireEvent.click(screen.getAllByRole("switch")[0]!);

    await waitFor(() =>
      expect(commands).toContainEqual({
        cmd: "set_project_container_state",
        args: { projectId: PROJECT_ID, enabled: false },
      }),
    );
  });

  test("a click switches a stopped project back on", async () => {
    const { commands } = await renderSection({
      units: fullProject(),
      recorded: { switchedOn: false, identity: IDENTITY },
    });

    fireEvent.click(screen.getAllByRole("switch")[0]!);

    await waitFor(() =>
      expect(commands).toContainEqual({
        cmd: "set_project_container_state",
        args: { projectId: PROJECT_ID, enabled: true },
      }),
    );
  });

  test("a project that never deposited is switched on, not refused", async () => {
    // Its pod file does not exist yet — or belongs to a ghost: the switch
    // reads off, and clicking it is how this project deposits its own
    // (review of PR #63).
    const { commands } = await renderSection({ units: fullProject(), recorded: null });

    fireEvent.click(screen.getAllByRole("switch")[0]!);

    await waitFor(() =>
      expect(commands).toContainEqual({
        cmd: "set_project_container_state",
        args: { projectId: PROJECT_ID, enabled: true },
      }),
    );
  });

  test("an unreadable reference copy disables the switch and names the failure", async () => {
    // An unreadable copy is an error, never "switched off": offering a
    // false OFF would invite a gesture on a state nothing could read.
    await renderSection({
      units: fullProject(),
      stateFailure: {
        kind: "initFailed",
        message: "unreadable pod reference copy",
        args: {},
      },
    });

    await waitFor(() => expect(screen.getByText("unreadable pod reference copy")).toBeTruthy());
    expect(screen.getAllByRole("switch")[0]?.getAttribute("data-disabled")).toBe("");
  });
});
