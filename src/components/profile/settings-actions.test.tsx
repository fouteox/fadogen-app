import { afterEach, expect, test } from "bun:test";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { SETTINGS } from "@/test/settings";
import { appKeys, profileKeys, settingsKeys } from "@/lib/query-keys";
import { useUpdaterStore } from "@/stores/updater";
import { AppUpdateCard } from "./app-update-card";
import { UserBlobExportCard } from "./user-blob-export-card";
import { AppBehaviorCard } from "./app-behavior-card";
import { GitHubCard } from "./github-card";
import { LanguageSelector } from "./language-selector";
import i18n from "@/i18n";

afterEach(async () => {
  cleanup();
  useUpdaterStore.getState().dismiss();
  useUpdaterStore.setState(useUpdaterStore.getInitialState(), true);
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  await i18n.changeLanguage("en");
});
const button = (name: string) => screen.getByRole("button", { name });
const ready = async (name: string) => screen.findByRole("button", { name });
test("the updater recovers, reports download progress, and starts installation only once", async () => {
  const client = testQueryClient();
  client.setQueryData(appKeys.version(), "1.0.0");
  let checks = 0;
  const checking = Promise.withResolvers<null>();
  const download = Promise.withResolvers<number>();
  const install = Promise.withResolvers<null>();
  let installs = 0;
  let restarts = 0;
  mockIPC((cmd, args) => {
    if (cmd === "plugin:updater|check") {
      checks++;
      if (checks === 1) return checking.promise;
      if (checks === 2) throw new Error("Offline");
      return { rid: 7, version: "2.0.0", currentVersion: "1.0.0", rawJson: {} };
    }
    if (cmd === "plugin:updater|download") {
      const channel = (args as { onEvent: { onmessage: (v: unknown) => void } }).onEvent;
      channel.onmessage({ event: "Started", data: { contentLength: 100 } });
      channel.onmessage({ event: "Progress", data: { chunkLength: 44 } });
      return download.promise;
    }
    if (cmd === "plugin:updater|install") {
      installs++;
      return install.promise;
    }
    if (cmd === "plugin:process|restart") restarts++;
    return null;
  });
  await renderWithProviders(<AppUpdateCard />, { client });
  fireEvent.click(button("Check for updates"));
  expect((await ready("Checking...")).hasAttribute("disabled")).toBe(true);
  await act(async () => checking.resolve(null));
  await screen.findByText("You're up to date!");
  fireEvent.click(button("Check again"));
  expect((await screen.findByRole("alert")).textContent).toBe(
    "Could not check for updates. Please try again later.",
  );
  fireEvent.click(button("Try again"));
  fireEvent.click(await ready("Download"));
  const progress = await screen.findByRole("progressbar", { name: "Downloading update..." });
  expect(progress.getAttribute("aria-valuenow")).toBe("44");
  await act(async () => download.resolve(12));
  const start = await ready("Install & Restart");
  fireEvent.click(start);
  fireEvent.click(start);
  expect(installs).toBe(1);
  expect(button("Installing...").hasAttribute("disabled")).toBe(true);
  expect(restarts).toBe(0);
  await act(async () => install.resolve(null));
  await waitFor(() => expect(restarts).toBe(1));
});

test("data export distinguishes failure, cancellation and successful save without showing the path", async () => {
  const pending = Promise.withResolvers<string | null>();
  let requests = 0;
  mockIPC((cmd) => {
    if (cmd !== "export_user_blob") return null;
    requests++;
    if (requests === 1) throw new Error("Sensitive path");
    if (requests === 2) return null;
    return pending.promise;
  });
  await renderWithProviders(<UserBlobExportCard />);
  fireEvent.click(button("Export"));
  expect((await screen.findByRole("alert")).textContent).toBe("Failed to export data.");
  await act(async () => fireEvent.click(button("Export")));
  await waitFor(() => expect(requests).toBe(2));
  expect(screen.queryByRole("alert") === null).toBe(true);
  expect(screen.queryByText("Data exported.") === null).toBe(true);
  fireEvent.click(button("Export"));
  await waitFor(() => expect(requests).toBe(3));
  expect(button("Export").hasAttribute("disabled")).toBe(true);
  await act(async () => pending.resolve("/private/example.fadogen"));
  await screen.findByText("Data exported.");
  expect(document.body.textContent).not.toContain("private");
});

test("startup settings retry a failed lookup and undo a refused preference", async () => {
  const client = testQueryClient();
  client.setQueryData(settingsKeys.all, SETTINGS);
  let enabled = false,
    reads = 0;
  const updates: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "plugin:autostart|is_enabled") {
      if (++reads === 1) throw new Error("Offline");
      return enabled;
    }
    if (cmd === "plugin:autostart|enable") enabled = true;
    if (cmd === "update_settings") {
      updates.push(args);
      if (updates.length === 1) throw new Error("Offline");
      return { ...SETTINGS, autostart: enabled };
    }
    return null;
  });
  await renderWithProviders(<AppBehaviorCard />, { client });
  const launch = screen.getByRole("switch", { name: "Launch at login" });
  const minimize = screen.getByRole("switch", { name: "Minimize on startup" });
  fireEvent.click(await ready("Retry"));
  await waitFor(() => expect(launch.hasAttribute("disabled")).toBe(false));
  fireEvent.click(minimize);
  await screen.findByRole("alert");
  expect(minimize.getAttribute("aria-checked")).toBe("false");
  fireEvent.click(launch);
  await waitFor(() => expect(launch.getAttribute("aria-checked")).toBe("true"));
  expect(updates).toEqual([
    { updates: { minimizeOnStartup: true } },
    { updates: { autostart: true } },
  ]);
});

test("GitHub trims the token, connects and disconnects without leaving it in the form", async () => {
  const client = testQueryClient();
  client.setQueryData(profileKeys.githubConnected(), false);
  const calls: unknown[] = [];
  mockIPC((cmd, args) => {
    calls.push([cmd, args]);
    return null;
  });
  await renderWithProviders(<GitHubCard />, { client });
  const input = screen.getByLabelText("Personal access token") as HTMLInputElement;
  expect(input.type).toBe("password");
  fireEvent.change(input, { target: { value: "  " } });
  await waitFor(() => expect(button("Connect").hasAttribute("disabled")).toBe(true));
  fireEvent.change(input, { target: { value: "  example  " } });
  fireEvent.click(button("Connect"));
  fireEvent.click(await ready("Disconnect"));
  const next = (await screen.findByLabelText("Personal access token")) as HTMLInputElement;
  expect(next.value).toBe("");
  expect(calls).toEqual([
    ["save_github_token", { token: "example" }],
    ["delete_github_token", {}],
  ]);
});

test("a failed language preference keeps the current language and reports the error", async () => {
  const client = testQueryClient();
  client.setQueryData(settingsKeys.all, SETTINGS);
  mockIPC((cmd) => {
    if (cmd === "update_settings") throw new Error("Offline");
    return null;
  });
  await renderWithProviders(<LanguageSelector />, { client });
  const select = screen.getByRole("combobox", { name: "Language" });
  fireEvent.keyDown(select, { key: "ArrowDown" });
  const french = await screen.findByRole("option", { name: "Français" });
  fireEvent.pointerDown(french, { pointerType: "mouse" });
  fireEvent.click(french);
  await screen.findByRole("alert");
  expect(i18n.language).toBe("en");
});

test("an unavailable release manifest shows translated recovery advice and keeps diagnostics in the log", async () => {
  const client = testQueryClient();
  client.setQueryData(appKeys.version(), "1.0.0");
  const logs: unknown[] = [];
  const raw = "Could not fetch a valid release JSON from the remote";
  mockIPC((cmd, args) => {
    if (cmd === "plugin:updater|check") throw new Error(raw);
    if (cmd === "plugin:log|log") logs.push(args);
    return null;
  });
  await renderWithProviders(<AppUpdateCard />, { client, language: "fr" });
  await act(async () => {
    await useUpdaterStore.getState().checkForUpdates();
  });
  expect((await screen.findByRole("alert")).textContent).toBe(
    "Impossible de vérifier les mises à jour. Réessayez plus tard.",
  );
  expect(document.body.textContent).not.toContain(raw);
  expect(JSON.stringify(logs)).toContain(raw);
});

test.each([
  ["download", "Could not download the update."],
  ["install", "Could not finish installing the update."],
])("identifies the failed update step during %s", async (step, message) => {
  const client = testQueryClient();
  client.setQueryData(appKeys.version(), "1.0.0");
  mockIPC((cmd) => {
    if (cmd === "plugin:updater|check")
      return { rid: 7, version: "2.0.0", currentVersion: "1.0.0", rawJson: {} };
    if (cmd === "plugin:updater|" + step) throw new Error("local path");
    if (cmd === "plugin:updater|download") return 12;
    return null;
  });
  await renderWithProviders(<AppUpdateCard />, { client });
  fireEvent.click(button("Check for updates"));
  fireEvent.click(await ready("Download"));
  if (step === "install") fireEvent.click(await ready("Install & Restart"));
  expect((await screen.findByRole("alert")).textContent).toBe(message);
  expect(button("Try again").hasAttribute("disabled")).toBe(false);
});
