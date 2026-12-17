import { afterEach, expect, test } from "bun:test";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { useUpdaterStore } from "./updater";

const state = useUpdaterStore.getState;
const release = { rid: 7, version: "2.0.0", currentVersion: "1.0.0", rawJson: {} };

afterEach(async () => {
  state().dismiss();
  await Promise.resolve();
  useUpdaterStore.setState(useUpdaterStore.getInitialState(), true);
  clearMocks();
});

test("a failed installation releases both resources before a fresh check", async () => {
  const closed: number[] = [];
  let checks = 0;
  mockIPC((cmd, args) => {
    if (cmd === "plugin:updater|check") return checks++ === 0 ? release : null;
    if (cmd === "plugin:updater|download") return 12;
    if (cmd === "plugin:updater|install") throw new Error("installation interrupted");
    if (cmd === "plugin:resources|close") closed.push((args as { rid: number }).rid);
    return null;
  });
  await state().checkForUpdates();
  await state().startDownload();
  await state().install();
  expect(state().failedStep).toBe("install");
  await state().checkForUpdates();
  expect(closed).toEqual([12, 7]);
  expect(state().status).toBe("up-to-date");
  expect(state().availableVersion).toBeNull();
});

test("failed logging cannot prevent recovery from an offline update server", async () => {
  mockIPC((cmd) => {
    if (cmd === "plugin:updater|check") throw new Error("offline");
    if (cmd === "plugin:log|log") throw new Error("logging unavailable");
    return null;
  });
  await state().checkForUpdates();
  expect(state().status).toBe("error");
  expect(state().failedStep).toBe("check");
});

test("logging failures do not block installation or restart", async () => {
  let restarted = 0;
  mockIPC((cmd) => {
    if (cmd === "plugin:updater|check") return release;
    if (cmd === "plugin:updater|download") return 12;
    if (cmd === "plugin:log|log") throw new Error("logging unavailable");
    if (cmd === "plugin:process|restart") restarted++;
    return null;
  });
  await state().checkForUpdates();
  await state().startDownload();
  await state().install();
  expect(restarted).toBe(1);
});

test("a dismissed check cannot reappear when its response arrives", async () => {
  const result = Promise.withResolvers<typeof release>();
  const closed: number[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "plugin:updater|check") return result.promise;
    if (cmd === "plugin:resources|close") closed.push((args as { rid: number }).rid);
    return null;
  });
  const pending = state().checkForUpdates();
  state().dismiss();
  result.resolve(release);
  await pending;
  expect(state().status).toBe("idle");
  expect(closed).toEqual([7]);
});

test("late progress from an interrupted transfer cannot affect a retry", async () => {
  const transfers: Array<{ onmessage: (event: unknown) => void }> = [];
  const retry = Promise.withResolvers<number>();
  mockIPC((cmd, args) => {
    if (cmd === "plugin:updater|check") return release;
    if (cmd === "plugin:updater|download") {
      transfers.push((args as { onEvent: (typeof transfers)[number] }).onEvent);
      if (transfers.length === 1) throw new Error("offline");
      return retry.promise;
    }
    return null;
  });
  await state().checkForUpdates();
  await state().startDownload();
  expect(state().failedStep).toBe("download");
  await state().checkForUpdates();
  const active = state().startDownload();
  await state().startDownload();
  try {
    expect(transfers).toHaveLength(2);
    transfers[1]!.onmessage({ event: "Progress", data: { chunkLength: 3 } });
    transfers[0]!.onmessage({ event: "Progress", data: { chunkLength: 44 } });
    expect(state().progress?.downloaded).toBe(3);
    transfers[1]!.onmessage({ event: "Started", data: { contentLength: 9 } });
    transfers[1]!.onmessage({ event: "Progress", data: { chunkLength: 2 } });
    expect(state().progress).toEqual({ contentLength: 9, downloaded: 2 });
  } finally {
    retry.resolve(12);
    await active;
  }
});

test("update diagnostics omit private URLs and local paths", async () => {
  const logs: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "plugin:updater|check")
      throw new Error("https://example.invalid/?key=synthetic-secret /home/example/file");
    if (cmd === "plugin:log|log") logs.push(args);
    return null;
  });
  await state().checkForUpdates();
  expect(logs).toHaveLength(1);
  expect(JSON.stringify(logs)).not.toContain("synthetic-secret");
  expect(JSON.stringify(logs)).not.toContain("/home/example");
});
