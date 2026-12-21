import { afterEach, describe, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { projectKeys } from "@/lib/query-keys";
import { sent } from "@/test/calls";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { DEV_MODE, type DevMode, type NativeOctaneState, type Project } from "@/types";
import { ProjectOctaneSection } from "./project-octane-section";

const PROJECT_ID = "11112222-3333-4444-5555-666677778888";

const RUNNING: NativeOctaneState = { state: "running", port: 49160 };
const EXITED: NativeOctaneState = {
  state: "exited",
  status: "exit status: 1",
  output: ["Could not open input file: artisan", "Octane server exited"],
};

/** The project the page holds, typed by the generated type. */
function project(mode: DevMode, octane: boolean): Project {
  return {
    id: PROJECT_ID,
    path: "/home/dev/Sites/shop",
    name: "shop",
    local_url: "https://shop.dev.localhost",
    php_version: "8.5",
    watched_directory_id: null,
    mode,
    mode_notice_acknowledged: true,
    sharing_password: null,
    sharing_password_hash: null,
    container_port: null,
    octane_port: octane ? 49160 : null,
    octane_admin_port: octane ? 49161 : null,
    process_port: null,
    manual_port: null,
    server: "php",
    container_born_on: false,
    octane,
    created_at: "2026-12-09T00:00:00Z",
    updated_at: "2026-12-09T00:00:00Z",
  };
}

afterEach(() => {
  // The mock runtime is global: left standing, it would answer the next
  // test's commands (Tauri's own caution).
  clearMocks();
});

/**
 * The section as the project page mounts it: the server state seeded where
 * the hook reads it, under mocked commands, so that none reaches a real
 * backend.
 */
async function renderSection({
  mode = DEV_MODE.NATIVE,
  octane = true,
  state = RUNNING,
  restarted = RUNNING,
  language = "en",
}: {
  mode?: DevMode;
  octane?: boolean;
  state?: NativeOctaneState;
  restarted?: NativeOctaneState;
  language?: string;
} = {}) {
  let current = state;
  const { calls } = mockCommands({
    getNativeOctaneState: () => current,
    restartNativeOctaneServer: () => {
      current = restarted;
      return restarted;
    },
    setProjectOctane: () => project(mode, !octane),
  });
  const client = testQueryClient();
  client.setQueryData(projectKeys.nativeOctane(PROJECT_ID), state);
  const { container } = await renderWithProviders(
    <ProjectOctaneSection project={project(mode, octane)} />,
    { language, client },
  );
  /** What a poll does under a mounted section: a new state lands in the
   *  cache and the section follows. */
  const observe = (next: NativeOctaneState) => {
    current = next;
    client.setQueryData(projectKeys.nativeOctane(PROJECT_ID), next);
  };
  return { container, calls, observe };
}

/** The tone the server row's indicator carries, or null without a row. */
function serverTone(container: HTMLElement): string | null {
  return container.querySelector("[data-tone]")?.getAttribute("data-tone") ?? null;
}

describe("the Octane toggle of a project", () => {
  test("says the pod runs Octane in the Container mode, with no server row", async () => {
    const { container, calls } = await renderSection({ mode: DEV_MODE.CONTAINER });

    expect(container.textContent).toContain("Runs the pod on octane:start");
    expect(serverTone(container)).toBeNull();
    // The Container mode has no native server to read.
    expect(sent(calls, "getNativeOctaneState")).toHaveLength(0);
  });

  test("says FrankenPHP runs Octane in the Native mode", async () => {
    const { container } = await renderSection();

    expect(container.textContent).toContain("Runs octane:start on Fadogen's FrankenPHP");
  });

  test("a click turns Octane on for this project", async () => {
    const { calls } = await renderSection({ octane: false, state: { state: "off" } });

    fireEvent.click(screen.getByRole("switch", { name: "Laravel Octane" }));

    await waitFor(() =>
      expect(sent(calls, "setProjectOctane")).toEqual([{ id: PROJECT_ID, octane: true }]),
    );
  });

  test("shows no server row while Octane is off", async () => {
    const { container } = await renderSection({ octane: false, state: { state: "off" } });

    expect(screen.getByRole("switch").getAttribute("aria-checked")).toBe("false");
    expect(serverTone(container)).toBeNull();
  });
});

describe("the native Octane server of a project", () => {
  test("shows a running server on its port", async () => {
    const { container } = await renderSection();

    expect(container.textContent).toContain("Running on port 49160");
    expect(serverTone(container)).toBe("active");
    expect(screen.getByRole("button", { name: "Restart" })).toBeDefined();
  });

  test("shows how the server exited and the last lines it printed", async () => {
    const { container } = await renderSection({ state: EXITED });

    expect(container.textContent).toContain("Exited: exit status: 1");
    expect(serverTone(container)).toBe("failed");
    const output = screen.getByLabelText("Last lines of the Octane server");
    expect(output.textContent).toBe("Could not open input file: artisan\nOctane server exited");
  });

  test("offers nothing while a start waits for the server", async () => {
    const { container } = await renderSection({ state: { state: "starting" } });

    expect(container.textContent).toContain("Starting");
    expect(screen.queryAllByRole("button").length).toBe(0);
  });

  test("starts an exited server again and shows it running", async () => {
    const { container, calls } = await renderSection({ state: EXITED });

    fireEvent.click(screen.getByRole("button", { name: "Start again" }));

    await waitFor(() =>
      expect(sent(calls, "restartNativeOctaneServer")).toEqual([{ id: PROJECT_ID }]),
    );
    await waitFor(() => expect(serverTone(container) === "active").toBe(true));
    expect(container.textContent).toContain("Running on port 49160");
    expect(screen.queryByLabelText("Last lines of the Octane server")).toBeNull();
  });

  test("follows a poll that finds the server exited", async () => {
    const { container, observe } = await renderSection();

    observe(EXITED);

    await waitFor(() => expect(serverTone(container) === "failed").toBe(true));
    expect(container.textContent).toContain("Exited: exit status: 1");
    expect(screen.getByRole("button", { name: "Start again" })).toBeDefined();
  });

  test("reads in French", async () => {
    const { container } = await renderSection({ state: EXITED, language: "fr" });

    expect(container.textContent).toContain("Terminé : exit status: 1");
    expect(screen.getByRole("button", { name: "Relancer" })).toBeDefined();
  });
});
