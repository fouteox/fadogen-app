import { afterEach, describe, expect, test } from "bun:test";
import { act, fireEvent, screen, waitFor, waitForElementToBeRemoved } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { modeKeys } from "@/lib/query-keys";
import { useDataCopyStore } from "@/stores/data-copy";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { IDENTITY, fullProject, modeStatus, projectUnit as unit } from "@/test/units";
import {
  DEV_MODE,
  type AppError,
  type CopyDue,
  type DevMode,
  type ProjectPodState_Serialize as ProjectPodState,
  type UnitStatus,
} from "@/types";
import { ProjectContainerSection } from "./project-container-section";

const PROJECT_ID = "11112222-3333-4444-5555-666677778888";

/** Every copy landed: what a settled project's recorded state carries. */
const NOTHING_OWED: CopyDue = { database: false, cache: false };

/** The recorded state of this project's pod, typed by the generated type. */
function recordedState(state: Partial<ProjectPodState> = {}): ProjectPodState {
  return {
    switchedOn: true,
    identity: IDENTITY,
    copyDue: NOTHING_OWED,
    carriesSchemaDump: false,
    ...state,
  };
}

afterEach(() => {
  // The mock runtime is global: left standing, it would answer the next
  // test's commands (Tauri's own caution).
  clearMocks();
  act(() => useDataCopyStore.getState().clearProject(PROJECT_ID));
});

/**
 * The section as the page mounts it: the observation, the recorded state and
 * the journals seeded where the hooks read them, under mocked commands that
 * let none reach a real backend (Tauri's own guidance for testing a frontend).
 */
async function renderSection({
  units = null,
  recorded = recordedState(),
  mode = DEV_MODE.CONTAINER,
  language = "en",
  logs = [],
  stateFailure = null,
}: {
  units?: UnitStatus[] | null;
  recorded?: ProjectPodState | null;
  mode?: DevMode;
  language?: string;
  logs?: string[];
  stateFailure?: AppError | null;
} = {}) {
  const { calls } = mockCommands({
    getModeStatus: () => modeStatus(units),
    getProjectContainerState: () => {
      // A thrown plain object is what a failing command answers: the
      // generated wrapper rethrows only real `Error`s, everything else
      // comes back as the typed error the UI reads.
      if (stateFailure !== null) throw stateFailure;
      return recorded;
    },
    setProjectContainerState: () => null,
    copyProjectDataIntoPod: () => null,
    keepProjectPodData: () => null,
  });
  const client = testQueryClient();
  client.setQueryData(modeKeys.status(), modeStatus(units));
  // Not seeded when the read is meant to fail: the query then runs against
  // the mock and lands in its error state, as it does on an unreadable copy.
  if (stateFailure === null) {
    client.setQueryData(modeKeys.projectContainerState(PROJECT_ID), recorded);
  }
  for (const observed of units ?? []) {
    client.setQueryData(modeKeys.unitLogs(observed.name), logs);
  }
  const { container } = await renderWithProviders(
    <ProjectContainerSection projectId={PROJECT_ID} mode={mode} />,
    { language, client },
  );
  /** What a poll does under a mounted section: a new observation lands in
   *  the cache and its subscribers follow. */
  const observe = (next: UnitStatus[] | null) =>
    client.setQueryData(modeKeys.status(), modeStatus(next));
  /** What the refetch after a gesture does: a new recorded state lands. */
  const record = (next: ProjectPodState | null) =>
    client.setQueryData(modeKeys.projectContainerState(PROJECT_ID), next);
  return { container, observe, record, calls };
}

/** The log buttons of the section, in row order: pod first, then members. */
function logButtons(): HTMLButtonElement[] {
  return screen.getAllByRole("button", { name: / Logs$/ }) as HTMLButtonElement[];
}

describe("the Units a project's page lists", () => {
  test.each([
    ["en", ["PHP", "Database", "Cache"]],
    ["fr", ["PHP", "Base de données", "Cache"]],
  ])("names the pod's members in %s, in order", async (language, expected) => {
    const { container } = await renderSection({ units: fullProject(), language });
    const text = container.textContent ?? "";
    for (const role of ["Pod", ...expected]) {
      const name = language === "fr" ? "Journal · " + role : role + " Logs";
      expect(screen.getByRole("button", { name }).getAttribute("aria-expanded")).toBe("false");
    }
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
    expect(container.querySelectorAll('[data-tone="failed"]')).toHaveLength(1);
    expect(screen.getByText("Failed")).toBeTruthy();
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
      recorded: recordedState({ switchedOn: false }),
    });
    expect(container.querySelectorAll('[data-tone="failed"]')).toHaveLength(0);
    expect(container.querySelectorAll('[data-tone="inactive"]')).toHaveLength(3);
  });

  test("a running Unit pulses", async () => {
    const { container } = await renderSection({ units: [unit("fadogen-app-pod.service", "pod")] });
    expect(container.querySelectorAll('[data-tone="active"]')).toHaveLength(1);
  });
});

describe("opening a journal from a project's page", () => {
  test("a click on a member opens that member's journal", async () => {
    await renderSection({ units: fullProject(), logs: ["a php line"] });

    fireEvent.click(logButtons()[1]!);

    expect(screen.getByRole("heading", { name: "fadogen-app-php Logs" })).toBeTruthy();
    expect(logButtons()[1]!.getAttribute("aria-expanded")).toBe("true");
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

    await waitForElementToBeRemoved(() =>
      screen.queryByRole("heading", { name: "fadogen-app-php Logs" }),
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
    const { calls } = await renderSection({ units: fullProject() });

    fireEvent.click(screen.getAllByRole("switch")[0]!);

    await waitFor(() =>
      expect(calls).toContainEqual({
        command: "setProjectContainerState",
        args: { projectId: PROJECT_ID, enabled: false },
      }),
    );
  });

  test("a click switches a stopped project back on", async () => {
    const { calls } = await renderSection({
      units: fullProject(),
      recorded: recordedState({ switchedOn: false }),
    });

    fireEvent.click(screen.getAllByRole("switch")[0]!);

    await waitFor(() =>
      expect(calls).toContainEqual({
        command: "setProjectContainerState",
        args: { projectId: PROJECT_ID, enabled: true },
      }),
    );
  });

  test("a project that never deposited is switched on, not refused", async () => {
    // Its pod file does not exist yet, or belongs to a ghost: the switch
    // reads off, and clicking it is how this project deposits its own
    // (review of PR #63).
    const { calls } = await renderSection({ units: fullProject(), recorded: null });

    fireEvent.click(screen.getAllByRole("switch")[0]!);

    await waitFor(() =>
      expect(calls).toContainEqual({
        command: "setProjectContainerState",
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

describe("a project whose data never reached its pod", () => {
  const OWED = /Not copied into the pod yet/;

  test.each([
    ["en", /Not copied into the pod yet: Database, Cache\./, "Copy now"],
    ["fr", /Pas encore copié dans le pod : Base de données, Cache\./, "Copier maintenant"],
  ])("names in %s the members that are owed it", async (language, text, action) => {
    await renderSection({
      units: fullProject(),
      recorded: recordedState({ copyDue: { database: true, cache: true } }),
      language,
    });
    expect(screen.getByText(text)).toBeTruthy();
    expect(screen.getByRole("button", { name: action })).toBeTruthy();
  });

  test("names the one member whose copy did not land", async () => {
    await renderSection({
      units: fullProject(),
      recorded: recordedState({ copyDue: { database: false, cache: true } }),
    });
    expect(screen.getByText(/Not copied into the pod yet: Cache\./)).toBeTruthy();
  });

  test.each([
    ["Copy now", "copyProjectDataIntoPod"],
    ["Keep the pod's data", "keepProjectPodData"],
  ] as const)("%s answers which side the project goes on with", async (action, command) => {
    const { calls } = await renderSection({
      units: fullProject(),
      recorded: recordedState({ copyDue: { database: true, cache: false } }),
    });

    fireEvent.click(screen.getByRole("button", { name: action }));

    await waitFor(() => expect(calls).toContainEqual({ command, args: { projectId: PROJECT_ID } }));
    expect(calls.some((call) => call.command === "setProjectContainerState")).toBe(false);
  });

  test.each([
    ["en", /Copying replaces what the pod wrote since, and Fadogen keeps a backup of it/],
    ["fr", /La copie remplace ce que le pod a écrit depuis, et Fadogen en garde une sauvegarde/],
  ])("says in %s what a copy replaces", async (language, text) => {
    await renderSection({
      units: fullProject(),
      recorded: recordedState({ copyDue: { database: true, cache: false } }),
      language,
    });
    expect(screen.getByText(text)).toBeTruthy();
  });

  test("no gesture reaches the pod while its data is travelling", async () => {
    await renderSection({
      units: fullProject(),
      recorded: recordedState({
        copyDue: { database: true, cache: false },
        applicationReady: true,
      }),
    });
    const gestures = () =>
      ["Copy now", "Keep the pod's data", "Rebuild and restart"].map((name) =>
        screen.getByRole("button", { name }).hasAttribute("disabled"),
      );
    const podSwitch = () => screen.getByRole("switch").getAttribute("data-disabled");
    expect(gestures()).toEqual([false, false, false]);
    expect(podSwitch()).toBeNull();

    act(() => useDataCopyStore.getState().setPhase(PROJECT_ID, "copying"));

    expect(gestures()).toEqual([true, true, true]);
    expect(podSwitch()).toBe("");
  });

  test("says nothing of a project whose copies landed", async () => {
    await renderSection({ units: fullProject() });
    expect(screen.queryByText(OWED)).toBeNull();
    expect(screen.queryByRole("button", { name: "Copy now" })).toBeNull();
  });

  test("goes away once the replayed copy has consumed the token", async () => {
    const { record } = await renderSection({
      units: fullProject(),
      recorded: recordedState({ copyDue: { database: true, cache: false } }),
    });
    expect(screen.getByText(OWED)).toBeTruthy();

    record(recordedState());

    await waitForElementToBeRemoved(() => screen.queryByText(OWED));
  });
});

describe("a project that carries a Laravel schema dump", () => {
  const NOTE = /cannot reload the schema dump/;

  test.each([
    ["en", /migrate:fresh, or db:wipe then migrate, cannot reload the schema dump/],
    ["fr", /migrate:fresh, ou db:wipe puis migrate, ne peuvent pas recharger le dump de schéma/],
  ])("says in %s that migrate:fresh cannot reload it", async (language, text) => {
    await renderSection({
      units: fullProject(),
      recorded: recordedState({ carriesSchemaDump: true }),
      language,
    });
    expect(screen.getByText(text)).toBeTruthy();
  });

  test("gives a way back that works: wipe, switch the pod off and on, migrate", async () => {
    await renderSection({
      units: fullProject(),
      recorded: recordedState({ carriesSchemaDump: true }),
    });
    const note = screen.getByText(NOTE).textContent ?? "";
    expect(note).toContain("db:wipe");
    expect(note).toContain("switch the pod off and on again");
    expect(note).toContain("database/schema/");
  });

  test("says nothing of a project without one", async () => {
    await renderSection({ units: fullProject() });
    expect(screen.queryByText(NOTE)).toBeNull();
  });

  test("follows the recorded state the backend sends", async () => {
    const { record } = await renderSection({ units: fullProject() });
    expect(screen.queryByText(NOTE)).toBeNull();

    record(recordedState({ carriesSchemaDump: true }));

    await waitFor(() => expect(screen.queryByText(NOTE)).toBeTruthy());
  });
});

test("the developer can rebuild a compiled server without switching the pod off", async () => {
  const { calls, record } = await renderSection({
    recorded: recordedState({ applicationReady: false }),
  });
  expect(screen.getByText(/Waiting for the application server/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Rebuild and restart" }));
  await waitFor(() =>
    expect(calls).toContainEqual({
      command: "setProjectContainerState",
      args: { projectId: PROJECT_ID, enabled: true },
    }),
  );
  record(recordedState({ applicationReady: true }));
  expect(await screen.findByText("The application server is listening.")).toBeTruthy();
});
