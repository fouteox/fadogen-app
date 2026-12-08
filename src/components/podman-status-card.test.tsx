import { afterEach, describe, expect, test } from "bun:test";
import { act, cleanup, screen, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { modeKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { modeStatus } from "@/test/units";
import type { HostWarning, MachineState, ModeStatus } from "@/types";
import { PodmanStatusCard } from "./podman-status-card";

afterEach(async () => {
  // The card unlistens when it unmounts, one promise later, and that goes
  // through the mocked event plugin: the tree comes down first, the mock
  // after it.
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  // The mock runtime is global: left standing, it would answer the next
  // test's commands, which is Tauri's own caution.
  clearMocks();
});

/** The status of a host that runs the Engine itself: Linux, no Machine. */
function localHostStatus(): ModeStatus {
  return { ...modeStatus([]), hasMachine: false, machine: null };
}

/**
 * The card as the dashboard mounts it: the status seeded where the hook
 * reads it, under a mocked IPC that answers the one command it could send
 * and carries the Machine events.
 */
async function renderCard(status: ModeStatus) {
  mockIPC((cmd) => (cmd === "get_mode_status" ? status : null), { shouldMockEvents: true });
  const client = testQueryClient();
  client.setQueryData(modeKeys.status(), status);
  const { container } = await renderWithProviders(<PodmanStatusCard />, { client });
  /** What a poll does under a mounted card. */
  const observe = (next: ModeStatus) => client.setQueryData(modeKeys.status(), next);
  const machineEvent = (state: MachineState) =>
    act(() => emit("mode:machine-state-changed", { state }));
  return { container, observe, machineEvent };
}

describe("the Machine line of the Engine card", () => {
  test("says the state of the Machine on a host that has one", async () => {
    await renderCard(modeStatus([]));
    expect(screen.getByText("Machine running")).toBeTruthy();
  });

  test("follows a reconciliation phase on a host that has a Machine", async () => {
    const { machineEvent } = await renderCard(modeStatus(null));
    expect(screen.getByText("Machine stopped")).toBeTruthy();
    await machineEvent("starting");
    await waitFor(() => expect(screen.getByText("Machine starting…")).toBeTruthy());
  });

  test("is absent on a host without a Machine", async () => {
    const { container } = await renderCard(localHostStatus());
    expect(screen.getByText("Podman")).toBeTruthy();
    expect(container.textContent).not.toContain("Machine");
  });

  test("stays absent on a host without a Machine when a poll lands", async () => {
    const { container, observe } = await renderCard(modeStatus([]));
    expect(screen.getByText("Machine running")).toBeTruthy();
    observe(localHostStatus());
    await waitFor(() => expect(container.textContent).not.toContain("Machine"));
  });

  test("stays absent on a host without a Machine whatever a Machine event claims", async () => {
    const { container, observe, machineEvent } = await renderCard(localHostStatus());
    await machineEvent("starting");
    expect(container.textContent).not.toContain("Machine");
    // The proof that the event had landed in this very tree, hidden and not
    // lost: the same card shows that phase as soon as a status gives the
    // host a Machine.
    observe(modeStatus(null));
    await waitFor(() => expect(screen.getByText("Machine starting…")).toBeTruthy());
  });

  test("never claims a missing Machine on a host without one", async () => {
    const { container } = await renderCard({ ...localHostStatus(), hasContainerProjects: true });
    expect(container.textContent).not.toContain("does not exist");
  });

  test("still claims a missing Machine where a container project needs one", async () => {
    const { container } = await renderCard({ ...modeStatus(null), machine: "absent" });
    expect(container.textContent).toContain("does not exist");
  });
});

describe("the host warnings of the Engine card", () => {
  const LINGER: HostWarning = {
    kind: "lingerDisabled",
    command: "sudo loginctl enable-linger 'admin'",
    stderr: "Could not enable linger: refused",
  };

  const NETWORK_ONLINE: HostWarning = {
    kind: "networkOnlineInactive",
    command:
      "sudo mkdir -p /etc/systemd/system/user@$(id -u).service.d\nsudo systemctl start network-online.target",
    state: "inactive",
  };

  test("shows none on a host whose checks passed", async () => {
    const { container } = await renderCard(localHostStatus());
    expect(container.textContent).not.toContain("loginctl");
  });

  test("says what a refused linger costs, the command to run and what the refusal said", async () => {
    await renderCard({ ...localHostStatus(), hostWarnings: [LINGER] });
    expect(screen.getByText(/pods stop when you log out/)).toBeTruthy();
    expect(screen.getByText(LINGER.command)).toBeTruthy();
    expect(screen.getByText(LINGER.stderr)).toBeTruthy();
  });

  test("follows a poll that brings the warning, then one that clears it", async () => {
    const { container, observe } = await renderCard(localHostStatus());
    observe({ ...localHostStatus(), hostWarnings: [LINGER] });
    await waitFor(() => expect(screen.getByText(LINGER.command)).toBeTruthy());
    observe(localHostStatus());
    await waitFor(() => expect(container.textContent).not.toContain("loginctl"));
  });

  test("says what an inactive network target costs and keeps the repair one command per line", async () => {
    const { container } = await renderCard({
      ...localHostStatus(),
      hostWarnings: [NETWORK_ONLINE],
    });
    expect(screen.getByText(/starts 90 seconds late/)).toBeTruthy();
    const code = container.querySelector("code");
    expect(code?.textContent).toBe(NETWORK_ONLINE.command);
    expect(code?.classList.contains("whitespace-pre-wrap")).toBe(true);
  });

  test("shows both warnings together, each with its own command", async () => {
    const { container } = await renderCard({
      ...localHostStatus(),
      hostWarnings: [LINGER, NETWORK_ONLINE],
    });
    expect(screen.getByText(/pods stop when you log out/)).toBeTruthy();
    expect(screen.getByText(/starts 90 seconds late/)).toBeTruthy();
    const commands = [...container.querySelectorAll("code")].map((code) => code.textContent);
    expect(commands).toEqual([LINGER.command, NETWORK_ONLINE.command]);
  });

  test("says on a host that has a Machine that it runs without user-mode networking", async () => {
    const warning: HostWarning = {
      kind: "userModeNetworkingOff",
      command:
        "podman machine stop\npodman machine set --user-mode-networking\npodman machine start",
    };
    const { container } = await renderCard({ ...modeStatus([]), hostWarnings: [warning] });
    expect(screen.getByText("Machine running")).toBeTruthy();
    expect(screen.getByText(/without user-mode networking/)).toBeTruthy();
    expect(container.querySelector("code")?.textContent).toBe(warning.command);
  });

  test("shows the setting of drives over 9p, then the commands that apply it", async () => {
    const warning: HostWarning = {
      kind: "drivesOver9p",
      file: "%USERPROFILE%\\.wslconfig",
      setting: "[wsl2]\nvirtiofs=true",
      command: "wsl --shutdown\npodman machine start",
    };
    const { container } = await renderCard({ ...modeStatus([]), hostWarnings: [warning] });
    expect(screen.getByText(/over 9p, the default of WSL/)).toBeTruthy();
    const blocks = [...container.querySelectorAll("code")];
    expect(blocks.map((code) => code.textContent)).toEqual([warning.setting, warning.command]);
    expect(blocks.every((code) => code.classList.contains("whitespace-pre-wrap"))).toBe(true);
  });

  test("lets a poll clear one warning and leave the other", async () => {
    const { container, observe } = await renderCard({
      ...localHostStatus(),
      hostWarnings: [LINGER, NETWORK_ONLINE],
    });
    observe({ ...localHostStatus(), hostWarnings: [NETWORK_ONLINE] });
    await waitFor(() => expect(container.textContent).not.toContain("loginctl"));
    expect(screen.getByText(/starts 90 seconds late/)).toBeTruthy();
  });
});

describe("the blocker of the Engine card", () => {
  /** A Windows host whose WSL lacks the kernel, Podman installed. */
  function withoutWsl(): ModeStatus {
    const status = modeStatus(null);
    return {
      ...status,
      podman: { ...status.podman, wslCommand: "wsl --update", unavailableReason: "wslUnavailable" },
    };
  }

  test("names the command a missing WSL asks of the user, beside the Podman it found", async () => {
    const { container } = await renderCard(withoutWsl());
    expect(screen.getByText("wsl --update").tagName).toBe("CODE");
    expect(container.textContent).toContain("WSL 2 is not available");
    expect(container.textContent).toContain("Version 6.0.2");
    expect(container.textContent).not.toContain("Podman is not installed");
  });

  test("drops the command once a poll finds WSL", async () => {
    const { container, observe } = await renderCard(withoutWsl());
    observe(modeStatus(null));
    await waitFor(() => expect(container.textContent).not.toContain("wsl --update"));
  });
});
