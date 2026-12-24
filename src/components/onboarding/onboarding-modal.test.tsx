import { afterEach, expect, test } from "bun:test";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { team } from "@/test/team";
import { mockCommands, type GeneratedIdentity } from "@/bindings";
import type { UserBlob } from "@/types";
import { settingsKeys } from "@/lib/query-keys";
import { SETTINGS } from "@/test/settings";
import { mockPlugins } from "@/test/plugins";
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
  let saves = 0;
  const { calls } = mockCommands({
    generateAgeKey: () => identity,
    createUserBlob: () => null,
    createTeam: () => team,
    updateSettings: () => {
      if (++saves === 1) return { ...initial, userName: "Camille" };
      if (saves === 2) return finalSave.promise;
      return { ...initial, userName: "Camille", onboardingCompleted: true };
    },
  });
  mockPlugins({ "plugin:log|log": () => {} });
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
  expect(calls.map(({ command }) => command)).toEqual([
    "generateAgeKey",
    "updateSettings",
    "createUserBlob",
    "createTeam",
    "updateSettings",
    "updateSettings",
  ]);
  expect(calls[1].args).toEqual({ updates: { userName: "Camille" } });
});

test("recovery keeps the selected file and phrase stable until the full import finishes", async () => {
  const key = Promise.withResolvers<string>();
  let saves = 0;
  let picks = 0;
  const { calls } = mockCommands({
    pickBlobFile: () => (++picks === 1 ? null : "C:\\Backups\\sample.fadogen"),
    importFromMnemonic: () => key.promise,
    importUserBlobFromFile: () => backup,
    updateSettings: () => {
      if (++saves === 1) return { ...initial, userName: "Camille" };
      if (saves === 2) throw new Error("Cannot finish");
      return { ...initial, onboardingCompleted: true };
    },
  });
  await open();
  fireEvent.click(button("Yes, I have a key"));
  fireEvent.click(button("Back"));
  fireEvent.click(button("Yes, I have a key"));
  const phrase = screen.getByRole("textbox", { name: /Recovery phrase/ });
  const name = screen.getByRole("textbox", { name: /Your name/ });
  fireEvent.change(phrase, { target: { value: "one two" } });
  expect(phrase.getAttribute("aria-invalid")).toBe("true");
  expect(button("Import").hasAttribute("disabled")).toBe(true);
  fireEvent.change(phrase, { target: { value: "  " + identity.mnemonic.toUpperCase() + "  " } });
  const pick = screen.getByText("Select a .fadogen file").closest("button")!;
  await act(async () => fireEvent.click(pick));
  expect(button("Import").hasAttribute("disabled")).toBe(true);
  fireEvent.click(pick);
  await screen.findByText("sample.fadogen");
  // Without a name, the restored profile could join no team.
  expect(button("Import").hasAttribute("disabled")).toBe(true);
  fireEvent.change(name, { target: { value: "  Camille  " } });
  fireEvent.click(button("Import"));
  await waitFor(() => expect(calls.length).toBe(4));
  expect(calls[2]).toEqual({
    command: "updateSettings",
    args: { updates: { userName: "Camille" } },
  });
  expect(calls[3]).toEqual({
    command: "importFromMnemonic",
    args: { mnemonic: identity.mnemonic },
  });
  for (const control of [name, phrase, pick, button("Back")])
    expect(control.hasAttribute("disabled")).toBe(true);
  await act(async () => key.resolve("example"));
  await screen.findByRole("alert");
  expect((phrase as HTMLTextAreaElement).value).toBe("");
  expect(calls[4]).toEqual({
    command: "importUserBlobFromFile",
    args: { filePath: "C:\\Backups\\sample.fadogen" },
  });
  fireEvent.click(button("Retry"));
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  expect(calls.map(({ command }) => command)).toEqual([
    "pickBlobFile",
    "pickBlobFile",
    "updateSettings",
    "importFromMnemonic",
    "importUserBlobFromFile",
    "updateSettings",
    "updateSettings",
  ]);
});
