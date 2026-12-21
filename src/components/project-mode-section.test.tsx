import { afterEach, describe, expect, test } from "bun:test";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { NativeSwitchPlan, Settings } from "@/bindings";
import { EMPTY_NATIVE_PLAN } from "@/lib/native-plan";
import { modeKeys, settingsKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { fullProject, modeStatus } from "@/test/units";
import { DEV_MODE, type DevMode, type Project } from "@/types";
import { ProjectModeSection } from "./project-mode-section";

const NOTE = {
  en: "The pod pins versions, it does not isolate the project's code from your machine.",
  fr: "Le pod épingle les versions, il n'isole pas le code du projet de votre machine.",
};

const SETTINGS: Settings = {
  onboardingCompleted: true,
  phpDefaultVersion: "8.4",
  theme: "system",
  userName: null,
  language: null,
  lastProjectMode: DEV_MODE.NATIVE,
  preferredIde: null,
  minimizeOnStartup: false,
  autostart: false,
  pkiCompleted: true,
  acmeEmail: null,
  modeDataNoticeAcknowledged: false,
};

function project(mode: DevMode): Project {
  return {
    id: "11112222-3333-4444-5555-666677778888",
    path: "/Users/dev/Sites/app",
    name: "app",
    local_url: "https://app.dev.localhost",
    runtime: "php",
    php_version: "8.4",
    watched_directory_id: null,
    mode,
    mode_notice_acknowledged: true,
    sharing_password: null,
    sharing_password_hash: null,
    container_port: mode === DEV_MODE.CONTAINER ? 49152 : null,
    octane_port: null,
    octane_admin_port: null,
    container_born_on: false,
    octane: false,
    created_at: "2026-09-18T00:00:00Z",
    updated_at: "2026-09-18T00:00:00Z",
  };
}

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
  mockIPC((cmd) => {
    switch (cmd) {
      case "plan_native_switch":
        return plan;
      case "get_mode_status":
        return modeStatus(fullProject());
      case "get_settings":
        return SETTINGS;
      default:
        return null;
    }
  });
  const client = testQueryClient();
  client.setQueryData(modeKeys.status(), modeStatus(fullProject()));
  client.setQueryData(settingsKeys.all, SETTINGS);
  return renderWithProviders(<ProjectModeSection project={project(mode)} />, { language, client });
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

describe("what entering the Container mode announces", () => {
  test("a native project reads, before it switches, what its way back will lose here", async () => {
    await renderSection(DEV_MODE.NATIVE, "en", {
      ...EMPTY_NATIVE_PLAN,
      warnings: [{ kind: "sharedServiceUnavailable", service: "typesense" }],
    });
    // The popup positions itself in a promise of its own, settled here.
    await act(async () => {
      fireEvent.click(screen.getByRole("combobox"));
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

describe("compiled Laravel projects", () => {
  test.each(["laravelGo", "laravelRust"] as const)(
    "starts %s with one click and no PHP plan",
    async (runtime) => {
      const calls: string[] = [];
      const site = { ...project(DEV_MODE.NATIVE), runtime, mode_notice_acknowledged: false };
      const client = testQueryClient();
      client.setQueryData(modeKeys.status(), modeStatus([]));
      client.setQueryData(settingsKeys.all, SETTINGS);
      mockIPC((cmd) => {
        calls.push(cmd);
        return null;
      });
      await renderWithProviders(<ProjectModeSection project={site} />, { client });
      expect(screen.queryByRole("combobox")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Start in Container mode" }));
      await waitFor(() => expect(calls.filter((cmd) => cmd === "set_project_mode").length).toBe(1));
      expect(calls).not.toContain("plan_native_switch");
    },
  );

  test("explains an unavailable engine and keeps a mixed root stopped", async () => {
    const client = testQueryClient();
    const status = modeStatus(null);
    status.podman.unavailableReason = "podmanNotInstalled";
    client.setQueryData(modeKeys.status(), status);
    client.setQueryData(settingsKeys.all, SETTINGS);
    mockIPC(() => null);
    const site = project(DEV_MODE.NATIVE);
    const { rerender } = await renderWithProviders(
      <ProjectModeSection project={{ ...site, runtime: "laravelGo" }} />,
      { client },
    );
    expect(screen.getByText("Podman is not installed")).toBeTruthy();
    expect(screen.getByRole("button").hasAttribute("disabled")).toBe(true);
    rerender(<ProjectModeSection project={{ ...site, runtime: "ambiguous" }} />);
    expect(screen.getByText(/Both Laravel Rust and Laravel Go/)).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });
});
