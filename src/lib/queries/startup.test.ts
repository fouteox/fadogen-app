import { afterEach, expect, test } from "bun:test";
import { onlineManager } from "@tanstack/react-query";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import type { CaddyStatusResponse, PkiStatus } from "@/types";
import { testQueryClient } from "@/test/render";
import { SETTINGS } from "@/test/settings";
import { blobQueries } from "./blob";
import { caddyQueries } from "./caddy";
import { identityQueries } from "./identity";
import { pkiQueries } from "./pki";
import { settingsQueries } from "./settings";

afterEach(() => clearMocks());

test("a disconnect during launch cannot pause local profile and proxy checks", async () => {
  const client = testQueryClient();
  client.mount();
  const online = onlineManager.isOnline();
  const pki: PkiStatus = { status: "Ready", refused_databases: [] };
  const proxy: CaddyStatusResponse = { status: "running", startupError: null };
  mockCommands({
    getSettings: () => SETTINGS,
    hasAgeKey: () => true,
    hasUserBlob: () => true,
    getPkiStatus: () => pki,
    getCaddyStatus: () => proxy,
  });
  try {
    onlineManager.setOnline(false);
    const reads = Promise.all([
      client.query(settingsQueries.get()),
      client.query(identityQueries.hasKey()),
      client.query(blobQueries.hasBlob()),
      client.query(pkiQueries.status()),
      client.query(caddyQueries.status()),
    ]);
    const paused = client
      .getQueryCache()
      .findAll({ fetchStatus: "paused" })
      .map((q) => q.queryKey);
    onlineManager.setOnline(true);
    await expect(reads).resolves.toEqual([SETTINGS, true, true, pki, proxy]);
    expect(paused).toEqual([]);
  } finally {
    onlineManager.setOnline(online);
    client.unmount();
    client.clear();
  }
});
