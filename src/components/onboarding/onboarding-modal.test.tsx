import { afterEach, expect, test } from "bun:test";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { team } from "@/test/team";
import type { GeneratedIdentity } from "@/bindings";
import type { UserBlob } from "@/types";
import { settingsKeys } from "@/lib/query-keys";
import { SETTINGS } from "@/test/settings";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { OnboardingModal } from "./onboarding-modal";

afterEach(() => {
  cleanup();
  clearMocks();
});
const initial = { ...SETTINGS, onboardingCompleted: false };
const identity: GeneratedIdentity = {
  publicKey: "example",
  mnemonic: Array(12).fill("exemple").join(" "),
};
const backup: UserBlob = {
  localTeams: [],
  currentTeamId: null,
  deviceNodeIds: [],
  personalBlobVersion: 1,
  githubToken: null,
  createdAt: 1,
  updatedAt: 2,
};
const button = (name: string) => screen.getByRole("button", { name });
async function open() {
  const client = testQueryClient();
  client.setQueryData(settingsKeys.all, initial);
  await renderWithProviders(<OnboardingModal />, { client });
}
test("a failed final save can be retried without creating the team or personal data twice", async () => {
  const finalSave = Promise.withResolvers<never>();
  const calls: string[] = [];
  let saves = 0;
  mockIPC((cmd, args) => {
    if (cmd.startsWith("plugin:")) return null;
    calls.push(cmd);
    if (cmd === "generate_age_key") return identity;
    if (cmd === "create_team") return team;
    if (cmd === "update_settings") {
      if (++saves === 1) {
        expect(args).toEqual({ updates: { userName: "Camille" } });
        return { ...initial, userName: "Camille" };
      }
      if (saves === 2) return finalSave.promise;
      return { ...initial, userName: "Camille", onboardingCompleted: true };
    }
    return null;
  });
  await open();
  fireEvent.click(button("No, I'm new"));
  const input = await screen.findByRole("textbox", { name: /Your name/ });
  expect(button("Continue").hasAttribute("disabled")).toBe(true);
  fireEvent.change(input, { target: { value: "  Camille  " } });
  expect(button("Continue").hasAttribute("disabled")).toBe(true);
  fireEvent.click(button("Copy to clipboard"));
  await screen.findByRole("button", { name: "Copied!" });
  expect(await navigator.clipboard.readText()).toBe(identity.mnemonic);
  const check = screen.getByRole("checkbox");
  fireEvent.click(check);
  fireEvent.click(button("Continue"));
  await waitFor(() => expect(saves).toBe(2));
  expect(input.isConnected).toBe(true);
  expect(input.hasAttribute("disabled")).toBe(true);
  await act(async () => finalSave.reject(new Error("Unavailable")));
  await screen.findByRole("alert");
  fireEvent.click(button("Retry"));
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  expect(calls).toEqual([
    "generate_age_key",
    "update_settings",
    "create_user_blob",
    "create_team",
    "update_settings",
    "update_settings",
  ]);
});

test("recovery keeps the selected file and phrase stable until the full import finishes", async () => {
  const calls: Array<[string, unknown]> = [];
  const key = Promise.withResolvers<string>();
  let saves = 0;
  let picks = 0;
  mockIPC((cmd, args) => {
    calls.push([cmd, args]);
    if (cmd === "pick_blob_file") return ++picks === 1 ? null : "C:\\Backups\\sample.fadogen";
    if (cmd === "import_from_mnemonic") return key.promise;
    if (cmd === "import_user_blob_from_file") return backup;
    if (cmd === "update_settings") {
      if (++saves === 1) throw new Error("Cannot finish");
      return { ...initial, onboardingCompleted: true };
    }
    return null;
  });
  await open();
  fireEvent.click(button("Yes, I have a key"));
  fireEvent.click(button("Back"));
  fireEvent.click(button("Yes, I have a key"));
  const phrase = screen.getByRole("textbox");
  fireEvent.change(phrase, { target: { value: "one two" } });
  expect(phrase.getAttribute("aria-invalid")).toBe("true");
  expect(button("Import").hasAttribute("disabled")).toBe(true);
  fireEvent.change(phrase, { target: { value: "  " + identity.mnemonic.toUpperCase() + "  " } });
  const pick = screen.getByText("Select a .fadogen file").closest("button")!;
  await act(async () => fireEvent.click(pick));
  expect(button("Import").hasAttribute("disabled")).toBe(true);
  fireEvent.click(pick);
  await screen.findByText("sample.fadogen");
  fireEvent.click(button("Import"));
  await waitFor(() => expect(calls.length).toBe(3));
  expect(calls[2]).toEqual(["import_from_mnemonic", { mnemonic: identity.mnemonic }]);
  for (const control of [phrase, pick, button("Back")])
    expect(control.hasAttribute("disabled")).toBe(true);
  await act(async () => key.resolve("example"));
  await screen.findByRole("alert");
  expect((phrase as HTMLTextAreaElement).value).toBe("");
  expect(calls[3]).toEqual([
    "import_user_blob_from_file",
    { filePath: "C:\\Backups\\sample.fadogen" },
  ]);
  fireEvent.click(button("Retry"));
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  expect(calls.map(([cmd]) => cmd)).toEqual([
    "pick_blob_file",
    "pick_blob_file",
    "import_from_mnemonic",
    "import_user_blob_from_file",
    "update_settings",
    "update_settings",
  ]);
});
