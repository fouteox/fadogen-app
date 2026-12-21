import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { datastoreKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { SingletonServiceSettingsDialog } from "./singleton-service-settings-dialog";

afterEach(() => clearMocks());

test("a changed port must be checked before Save, including after a failed probe", async () => {
  const values: number[] = [];
  let attempts = 0;
  mockCommands({
    validateServicePort: () => {
      attempts++;
      if (attempts === 1) throw new Error("offline");
      if (attempts === 2) return { status: "in_use_by_service", serviceId: "redis-7" };
      return { status: "available" };
    },
  });
  const client = testQueryClient();
  client.setQueryData(datastoreKeys.databases(), []);
  client.setQueryData(datastoreKeys.caches(), []);
  await renderWithProviders(
    <SingletonServiceSettingsDialog
      open
      mode="config"
      serviceName="MariaDB"
      onOpenChange={() => {}}
      onSubmit={(port) => values.push(port)}
      defaultPort={3306}
      isSubmitting={false}
    />,
    { client },
  );
  const port = screen.getByRole("spinbutton", { name: "Port" });
  const save = screen.getByRole("button", { name: "Save" });
  fireEvent.change(port, { target: { value: "70000" } });
  expect(port.getAttribute("aria-invalid")).toBe("true");
  expect(save.hasAttribute("disabled")).toBe(true);
  fireEvent.change(port, { target: { value: "6379" } });
  expect(save.hasAttribute("disabled")).toBe(true);
  fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("redis-7"));
  expect(save.hasAttribute("disabled")).toBe(true);
  fireEvent.change(port, { target: { value: "3307" } });
  expect(screen.queryByRole("alert") === null).toBe(true);
  await waitFor(() => expect(save.hasAttribute("disabled")).toBe(false));
  fireEvent.click(save);
  expect(values).toEqual([3307]);
});
