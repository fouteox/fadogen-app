import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { settingsKeys } from "@/lib/query-keys";
import { SETTINGS } from "@/test/settings";
import { AcmeEmailCard } from "./acme-email-card";

afterEach(() => clearMocks());

test("an invalid ACME address stays editable without writing settings", async () => {
  const client = testQueryClient();
  client.setQueryData(settingsKeys.all, SETTINGS);
  const commands: string[] = [];
  mockIPC((command) => {
    commands.push(command);
    return { ...SETTINGS, acmeEmail: "test@example.org" };
  });
  await renderWithProviders(<AcmeEmailCard />, { client });
  const input = screen.getByRole("textbox", { name: "ACME email" });
  fireEvent.change(input, { target: { value: "wrong@" } });
  fireEvent.blur(input);
  expect(input.getAttribute("aria-describedby")).toBe(screen.getByRole("alert").id);
  expect(commands).toEqual([]);
  fireEvent.change(input, { target: { value: "test@example.org" } });
  expect(screen.queryByRole("alert") === null).toBe(true);
  fireEvent.blur(input);
  await waitFor(() => expect(commands).toEqual(["update_settings"]));
  await waitFor(() => expect(input.hasAttribute("disabled")).toBe(false));
});
