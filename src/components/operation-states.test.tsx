import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { integrationKeys } from "@/lib/query-keys";
import { server } from "@/test/server";
import type { ServerProvisioningController } from "@/hooks/use-server-provisioning";
import { PkiSetupDialog } from "./pki-setup-dialog";
import { InstallProgress } from "./install-progress";
import { ToolVersionRow } from "./tool-version-row";
import { ServerProvisioningView } from "./servers/server-provisioning-view";
import "@/i18n";
afterEach(() => clearMocks());
const button = (name: string) => screen.getByRole("button", { name });
test("certificate setup without certutil requires confirmation and retries once after an error", async () => {
  const pending = Promise.withResolvers<never>();
  let calls = 0;
  const completed: string[][] = [];
  mockCommands({ setupPki: () => (++calls === 1 ? pending.promise : ["/home/demo/.pki/nssdb"]) });
  await renderWithProviders(
    <PkiSetupDialog
      status={{ status: "NeedsInstallation", certutil_command: "demo" }}
      onComplete={(refused) => completed.push(refused)}
    />,
  );
  expect(button("Continue").hasAttribute("disabled")).toBe(true);
  const check = screen.getByRole("checkbox", { name: "I understand, continue without certutil" });
  fireEvent.click(check);
  fireEvent.click(button("Continue"));
  expect(button("Setting up...").hasAttribute("disabled")).toBe(true);
  expect(check.hasAttribute("disabled") || check.getAttribute("aria-disabled") === "true").toBe(
    true,
  );
  fireEvent.click(button("Setting up..."));
  pending.reject(new Error("refused"));
  await screen.findByText("refused");
  expect(calls).toBe(1);
  fireEvent.click(button("Continue"));
  await waitFor(() => expect(completed).toEqual([["/home/demo/.pki/nssdb"]]));
  expect(calls).toBe(2);
});
test("installation and tool progress follow successive events and release their controls", async () => {
  mockCommands();
  const { rerender } = await renderWithProviders(
    <InstallProgress downloadProgress={null} isOperating />,
  );
  expect(screen.getByRole("status").textContent).toContain("Installation in progress");
  const value = () => screen.getByRole("progressbar").getAttribute("aria-valuenow");
  rerender(<InstallProgress downloadProgress={{ percentage: 14 }} />);
  expect(value()).toBe("14");
  rerender(<InstallProgress downloadProgress={{ percentage: 33 }} installPhase="downloading" />);
  expect(value()).toBe("33");
  rerender(<InstallProgress downloadProgress={null} installPhase="extracting" />);
  expect(screen.getByRole("status").textContent).toContain("Extracting");
  let updates = 0;
  const props = {
    label: "demo",
    isInstalled: true,
    isDefault: false,
    updateAvailable: true,
    isOperating: false,
    onDownload: () => {},
    onUpdate: () => updates++,
  };
  rerender(<ToolVersionRow {...props} downloadProgress={{ percentage: 48 }} />);
  expect(value()).toBe("48");
  rerender(
    <ToolVersionRow {...props} downloadProgress={{ percentage: 84 }} installPhase="downloading" />,
  );
  expect(value()).toBe("84");
  rerender(<ToolVersionRow {...props} downloadProgress={null} />);
  fireEvent.click(button("Update"));
  expect(updates).toBe(1);
});
test("server provisioning switches from waiting to retry and cancel, with a read-only member view", async () => {
  mockCommands();
  const client = testQueryClient();
  client.setQueryData(integrationKeys.providers(), []);
  let retries = 0,
    cancels = 0;
  const initial: ServerProvisioningController = {
    phase: "waiting-for-ip",
    progress: "",
    logs: [],
    canCancel: false,
    isCanceling: false,
    failureMessage: null,
    retry: () => retries++,
    cancel: () => cancels++,
  };
  const view = (state: Partial<ServerProvisioningController>, admin = true) => (
    <ServerProvisioningView
      server={{
        ...server,
        managedUsername: null,
        status: state.phase === "failed" ? "failed" : "provisioning",
      }}
      provisioning={{ ...initial, ...state }}
      isAdmin={admin}
    />
  );
  const { rerender } = await renderWithProviders(view({}), { client });
  expect(screen.getByRole("status").textContent).toContain("assign an IP address");
  const failed: Partial<ServerProvisioningController> = {
    phase: "failed",
    failureMessage: "offline",
    logs: ["sample line"],
  };
  rerender(view(failed, false));
  expect(screen.queryByRole("button", { name: "Retry" }) === null).toBe(true);
  rerender(view(failed));
  expect(screen.getByRole("alert").textContent).toBe("offline");
  await screen.findByText("sample line");
  fireEvent.click(button("Retry"));
  expect(retries).toBe(1);
  rerender(view({ phase: "provisioning" }));
  expect(button("Provisioning...").hasAttribute("disabled")).toBe(true);
  rerender(view({ phase: "provisioning", canCancel: true }));
  fireEvent.click(button("Cancel provisioning"));
  rerender(view({ phase: "provisioning", canCancel: true, isCanceling: true }));
  expect(button("Cancel provisioning").hasAttribute("disabled")).toBe(true);
  expect(cancels).toBe(1);
});
