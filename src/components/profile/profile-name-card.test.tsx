import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { settingsKeys } from "@/lib/query-keys";
import { SETTINGS } from "@/test/settings";
import { ProfileNameCard } from "./profile-name-card";

afterEach(() => clearMocks());

test("a profile restored without a name gets one, and cannot lose it", async () => {
  const client = testQueryClient();
  client.setQueryData(settingsKeys.all, { ...SETTINGS, userName: null });
  const { calls } = mockCommands({
    updateSettings: ({ updates }) => ({ ...SETTINGS, userName: updates.userName ?? null }),
  });
  await renderWithProviders(<ProfileNameCard />, { client });
  const input = screen.getByRole("textbox", { name: "Your name" });

  fireEvent.change(input, { target: { value: "  Camille  " } });
  fireEvent.blur(input);
  await waitFor(() =>
    expect(calls).toEqual([
      { command: "updateSettings", args: { updates: { userName: "Camille" } } },
    ]),
  );
  await waitFor(() => expect(input.hasAttribute("disabled")).toBe(false));

  fireEvent.change(input, { target: { value: "   " } });
  fireEvent.blur(input);
  expect(input.getAttribute("aria-describedby")).toBe(screen.getByRole("alert").id);
  expect(calls).toHaveLength(1);
});
