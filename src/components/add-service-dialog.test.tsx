import { afterEach, expect, test } from "bun:test";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { AvailableServiceVersion, PortValidation } from "@/bindings";
import { datastoreKeys } from "@/lib/query-keys";
import { MARIADB } from "@/test/datastore";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { chooseOption } from "@/test/select";
import { AddServiceDialog } from "./add-service-dialog";

afterEach(() => clearMocks());
const available: AvailableServiceVersion[] = ["10", "11"].map((major) => ({
  serviceType: "mariadb",
  category: "database",
  displayName: "MariaDB",
  major,
  latest: major + ".0",
  isInstalled: false,
}));
const button = (name: string) => screen.getByRole("button", { name });
async function renderDialog() {
  const validation: PortValidation = {
    status: "in_use_by_system",
    processName: "example",
    pid: 123,
  };
  mockIPC((cmd) => (cmd === "validate_service_port" ? validation : 3306));
  const client = testQueryClient();
  client.setQueryData(datastoreKeys.databases(), []);
  client.setQueryData(datastoreKeys.caches(), []);
  const installed: unknown[] = [];
  let open = true;
  await renderWithProviders(
    <AddServiceDialog
      open
      category="database"
      availableServices={available}
      onInstall={(...args) => installed.push(args)}
      isInstalling={false}
      onOpenChange={(v) => {
        open = v;
      }}
    />,
    { client },
  );
  return { client, installed, open: () => open };
}
test("a service change suggests the port, warns on a system conflict and records explicit startup settings", async () => {
  const { installed, open } = await renderDialog();
  expect(screen.getByLabelText("Service").textContent).toContain("MariaDB 11");
  await chooseOption("Service", /MariaDB 10/);
  const port = screen.getByLabelText("Port") as HTMLInputElement;
  await waitFor(() => expect(port.value).toBe("3306"));
  fireEvent.change(port, { target: { value: "65536" } });
  expect(button("Install").hasAttribute("disabled")).toBe(true);
  fireEvent.change(port, { target: { value: "3500" } });
  expect(button("Install").hasAttribute("disabled")).toBe(true);
  await screen.findByText(/example .*123/);
  fireEvent.click(screen.getByRole("checkbox", { name: "Start automatically" }));
  fireEvent.click(button("Install"));
  await waitFor(() => expect(installed.length).toBe(1));
  expect(installed[0]).toEqual([available[0], 3500, false]);
  fireEvent.click(button("Cancel"));
  expect(open()).toBe(false);
});
test("an installed version disappears from the selection even when the dialog was already open", async () => {
  const { client, installed, open } = await renderDialog();
  await screen.findByText(/example .*123/);
  await act(async () => {
    client.setQueryData(datastoreKeys.databases(), [MARIADB]);
  });
  await waitFor(() => expect(button("Install").hasAttribute("disabled")).toBe(true));
  expect(screen.getByLabelText("Service").textContent).toContain("Select a service");
  fireEvent.submit(button("Install").closest("form")!);
  expect(installed.length).toBe(0);
  await chooseOption("Service", /MariaDB 10/);
  await screen.findByText(/example .*123/);
  fireEvent.click(button("Install"));
  await waitFor(() => expect(installed.length).toBe(1));
  expect(installed[0]).toEqual([available[0], 3306, true]);
  await act(async () => {
    client.setQueryData(datastoreKeys.databases(), [
      MARIADB,
      { ...MARIADB, id: "ten", major: "10" },
    ]);
  });
  fireEvent.click(await screen.findByRole("button", { name: "Close" }));
  expect(open()).toBe(false);
});
