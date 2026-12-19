import { afterEach, expect, test } from "bun:test";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { mockPlugins, RELEASE, type DownloadChannel } from "@/test/plugins";
import { useUpdaterStore } from "./updater";

const state = useUpdaterStore.getState;

afterEach(async () => {
  state().dismiss();
  await Promise.resolve();
  useUpdaterStore.setState(useUpdaterStore.getInitialState(), true);
  clearMocks();
});

test("a failed installation releases both resources before a fresh check", async () => {
  const closed: number[] = [];
  let checks = 0;
  mockCommands();
  mockPlugins({
    "plugin:updater|check": () => (checks++ === 0 ? RELEASE : null),
    "plugin:updater|download": () => 12,
    "plugin:updater|install": () => {
      throw new Error("installation interrupted");
    },
    "plugin:resources|close": ({ rid }) => void closed.push(rid),
    "plugin:log|log": () => {},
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
  mockCommands();
  mockPlugins({
    "plugin:updater|check": () => {
      throw new Error("offline");
    },
    "plugin:log|log": () => {
      throw new Error("logging unavailable");
    },
  });
  await state().checkForUpdates();
  expect(state().status).toBe("error");
  expect(state().failedStep).toBe("check");
});

test("logging failures do not block installation or restart", async () => {
  let restarted = 0;
  mockCommands();
  mockPlugins({
    "plugin:updater|check": () => RELEASE,
    "plugin:updater|download": () => 12,
    "plugin:updater|install": () => {},
    "plugin:log|log": () => {
      throw new Error("logging unavailable");
    },
    "plugin:resources|close": () => {},
    "plugin:process|restart": () => void restarted++,
  });
  await state().checkForUpdates();
  await state().startDownload();
  await state().install();
  expect(restarted).toBe(1);
});

test("a dismissed check cannot reappear when its response arrives", async () => {
  const result = Promise.withResolvers<typeof RELEASE>();
  const closed: number[] = [];
  mockCommands();
  mockPlugins({
    "plugin:updater|check": () => result.promise,
    "plugin:resources|close": ({ rid }) => void closed.push(rid),
  });
  const pending = state().checkForUpdates();
  state().dismiss();
  result.resolve(RELEASE);
  await pending;
  expect(state().status).toBe("idle");
  expect(closed).toEqual([7]);
});

test("late progress from an interrupted transfer cannot affect a retry", async () => {
  const transfers: DownloadChannel[] = [];
  const retry = Promise.withResolvers<number>();
  mockCommands();
  mockPlugins({
    "plugin:updater|check": () => RELEASE,
    "plugin:updater|download": ({ onEvent }) => {
      transfers.push(onEvent);
      if (transfers.length === 1) throw new Error("offline");
      return retry.promise;
    },
    "plugin:resources|close": () => {},
    "plugin:log|log": () => {},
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
  mockCommands();
  mockPlugins({
    "plugin:updater|check": () => {
      throw new Error("https://example.invalid/?key=synthetic-secret /home/example/file");
    },
    "plugin:log|log": (entry) => void logs.push(entry),
  });
  await state().checkForUpdates();
  expect(logs).toHaveLength(1);
  expect(JSON.stringify(logs)).not.toContain("synthetic-secret");
  expect(JSON.stringify(logs)).not.toContain("/home/example");
});
