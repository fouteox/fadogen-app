import { afterEach, expect, test } from "bun:test";
import { onlineManager } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { PkiStatus } from "@/bindings";
import type { CaddyStatusResponse } from "@/types";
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
  const pki: PkiStatus = { status: "Ready" };
  const proxy: CaddyStatusResponse = { status: "running", startupError: null };
  mockIPC((command) => {
    switch (command) {
      case "get_settings":
        return SETTINGS;
      case "has_age_key":
      case "has_user_blob":
        return true;
      case "get_pki_status":
        return pki;
      case "get_caddy_status":
        return proxy;
      default:
        throw new Error(command);
    }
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
