import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { settingsKeys } from "@/lib/query-keys";
import { SETTINGS } from "@/test/settings";
import { AcmeEmailCard } from "./acme-email-card";

afterEach(() => clearMocks());

test("an invalid ACME address stays editable without writing settings", async () => {
  const client = testQueryClient();
  client.setQueryData(settingsKeys.all, SETTINGS);
  const { calls } = mockCommands({
    updateSettings: () => ({ ...SETTINGS, acmeEmail: "test@example.org" }),
  });
  await renderWithProviders(<AcmeEmailCard />, { client });
  const input = screen.getByRole("textbox", { name: "ACME email" });
  fireEvent.change(input, { target: { value: "wrong@" } });
  fireEvent.blur(input);
  expect(input.getAttribute("aria-describedby")).toBe(screen.getByRole("alert").id);
  expect(calls).toEqual([]);
  fireEvent.change(input, { target: { value: "test@example.org" } });
  expect(screen.queryByRole("alert") === null).toBe(true);
  fireEvent.blur(input);
  await waitFor(() =>
    expect(calls).toEqual([
      { command: "updateSettings", args: { updates: { acmeEmail: "test@example.org" } } },
    ]),
  );
  await waitFor(() => expect(input.hasAttribute("disabled")).toBe(false));
});
