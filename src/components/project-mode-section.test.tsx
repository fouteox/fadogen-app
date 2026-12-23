import { afterEach, describe, expect, test } from "bun:test";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import type { NativeSwitchPlan } from "@/types";
import { EMPTY_NATIVE_PLAN } from "@/lib/native-plan";
import { modeKeys, settingsKeys } from "@/lib/query-keys";
import { useDataCopyStore } from "@/stores/data-copy";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { projectFixture } from "@/test/project";
import { SETTINGS } from "@/test/settings";
import { fullProject, modeStatus } from "@/test/units";
import { DEV_MODE, type DevMode } from "@/types";
import { ProjectModeSection } from "./project-mode-section";

const NOTE = {
  en: "The pod pins versions, it does not isolate the project's code from your machine.",
  fr: "Le pod épingle les versions, il n'isole pas le code du projet de votre machine.",
};

afterEach(() => {
  // The mock runtime is global: left standing, it would answer the next
  // test's commands, which Tauri's own documentation warns about.
  clearMocks();
});

/** The section as the page mounts it, its reads seeded and no command reaching a backend. */
async function renderSection(
  mode: DevMode,
  language = "en",
  plan: NativeSwitchPlan = EMPTY_NATIVE_PLAN,
) {
  mockCommands({ planNativeSwitch: () => plan });
  const client = testQueryClient();
  client.setQueryData(modeKeys.status(), modeStatus(fullProject()));
  client.setQueryData(settingsKeys.all, SETTINGS);
  return renderWithProviders(<ProjectModeSection project={projectFixture(mode)} />, {
    language,
    client,
  });
}

describe("what a project's page says of the Container mode", () => {
  test.each([
    ["en", NOTE.en],
    ["fr", NOTE.fr],
  ])("a container project reads in %s that its pod isolates nothing", async (language, note) => {
    await renderSection(DEV_MODE.CONTAINER, language);
    expect(screen.getByText(note)).toBeTruthy();
  });

  test("the note stands next to the mode's own description", async () => {
    await renderSection(DEV_MODE.CONTAINER);
    const description = screen.getByText("Served from this project's pod");
    expect(description.parentElement?.textContent).toContain(NOTE.en);
  });

  test("a native project, which has no pod, does not read it", async () => {
    await renderSection(DEV_MODE.NATIVE);
    expect(screen.getByText("Served from the PHP-FPM of its version")).toBeTruthy();
    expect(screen.queryByText(NOTE.en)).toBeNull();
  });
});

test("the mode cannot change again while the project's data is travelling", async () => {
  // The page may have been reopened since the gesture: the copy itself says
  // it is still running.
  await renderSection(DEV_MODE.CONTAINER);
  const mode = () => screen.getByRole("combobox", { name: "Local mode" });
  expect(mode().hasAttribute("disabled")).toBe(false);

  const projectId = projectFixture(DEV_MODE.CONTAINER).id;
  act(() => useDataCopyStore.getState().setPhase(projectId, "copying"));
  expect(mode().hasAttribute("disabled")).toBe(true);

  act(() => useDataCopyStore.getState().clearProject(projectId));
  expect(mode().hasAttribute("disabled")).toBe(false);
});

describe("what entering the Container mode announces", () => {
  test("a native project reads, before it switches, what its way back will lose here", async () => {
    await renderSection(DEV_MODE.NATIVE, "en", {
      ...EMPTY_NATIVE_PLAN,
      warnings: [{ kind: "sharedServiceUnavailable", service: "typesense" }],
    });
    // The popup positions itself in a promise of its own, settled here.
    await act(async () => {
      fireEvent.click(screen.getByRole("combobox", { name: "Local mode" }));
    });
    // Base UI only commits a mouse click that started on the item itself.
    const option = await screen.findByRole("option", { name: "Container" });
    await act(async () => {
      fireEvent.pointerDown(option, { pointerType: "mouse" });
      fireEvent.click(option, { detail: 1 });
    });
    // The plan is read over IPC, outside any event handler.
    await waitFor(() =>
      expect(screen.getByText(/Typesense has no native build on this system/)).toBeTruthy(),
    );
    expect(screen.getByText("On the way back")).toBeTruthy();
    const confirm = screen.getByRole("button", { name: "Switch to Container mode" });
    expect(confirm.hasAttribute("disabled")).toBe(false);
  });
});

test.each(["laravel-rust", "laravel-go"] as const)(
  "one click runs %s in a pod after the data notice",
  async (server) => {
    const { calls } = mockCommands({
      planNativeSwitch: () => EMPTY_NATIVE_PLAN,
      setProjectMode: () => null,
    });
    const project = { ...projectFixture(DEV_MODE.NATIVE), server, mode_notice_acknowledged: true };
    const client = testQueryClient();
    client.setQueryData(modeKeys.status(), modeStatus(fullProject()));
    client.setQueryData(settingsKeys.all, SETTINGS);
    await renderWithProviders(<ProjectModeSection project={project} />, { language: "en", client });
    expect(screen.queryByText(/PHP-FPM/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Run in container" }));
    await waitFor(() =>
      expect(calls).toContainEqual({
        command: "setProjectMode",
        args: { projectId: project.id, mode: DEV_MODE.CONTAINER, planAccepted: false },
      }),
    );
  },
);
