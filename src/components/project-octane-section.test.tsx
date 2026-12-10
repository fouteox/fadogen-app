import { afterEach, describe, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { projectKeys } from "@/lib/query-keys";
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
 * the hook reads it, under a mocked IPC that answers every command the
 * section could send and lets none reach a real backend.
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
  const commands: { cmd: string; args: unknown }[] = [];
  let current = state;
  mockIPC((cmd, args) => {
    commands.push({ cmd, args });
    switch (cmd) {
      case "get_native_octane_state":
        return current;
      case "restart_native_octane_server":
        current = restarted;
        return restarted;
      case "set_project_octane":
        return project(mode, !octane);
      default:
        return null;
    }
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
  return { container, commands, observe };
}

/** The tone the server row's indicator carries, or null without a row. */
function serverTone(container: HTMLElement): string | null {
  return container.querySelector("[data-tone]")?.getAttribute("data-tone") ?? null;
}

describe("the Octane toggle of a project", () => {
  test("says the pod runs Octane in the Container mode, with no server row", async () => {
    const { container, commands } = await renderSection({ mode: DEV_MODE.CONTAINER });

    expect(container.textContent).toContain("Runs the pod on octane:start");
    expect(serverTone(container)).toBeNull();
    // The Container mode has no native server to read.
    expect(commands.some(({ cmd }) => cmd === "get_native_octane_state")).toBe(false);
  });

  test("says FrankenPHP runs Octane in the Native mode", async () => {
    const { container } = await renderSection();

    expect(container.textContent).toContain("Runs octane:start on Fadogen's FrankenPHP");
  });

  test("says where native Octane runs on a platform without it, and shows no server", async () => {
    const { container } = await renderSection({ state: { state: "unsupported" } });

    expect(container.textContent).toContain(
      "Octane runs in the Native mode on macOS and Linux only for now",
    );
    expect(serverTone(container)).toBeNull();
  });

  test("a click turns Octane on for this project", async () => {
    const { commands } = await renderSection({ octane: false, state: { state: "off" } });

    fireEvent.click(screen.getByRole("switch"));

    await waitFor(() =>
      expect(
        commands.some(
          ({ cmd, args }) =>
            cmd === "set_project_octane" &&
            JSON.stringify(args) === JSON.stringify({ id: PROJECT_ID, octane: true }),
        ),
      ).toBe(true),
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
    const { container, commands } = await renderSection({ state: EXITED });

    fireEvent.click(screen.getByRole("button", { name: "Start again" }));

    await waitFor(() =>
      expect(
        commands.some(
          ({ cmd, args }) =>
            cmd === "restart_native_octane_server" &&
            JSON.stringify(args) === JSON.stringify({ id: PROJECT_ID }),
        ),
      ).toBe(true),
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
