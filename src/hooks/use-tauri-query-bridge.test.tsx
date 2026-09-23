import { afterEach, describe, expect, test } from "bun:test";
import type { ReactNode } from "react";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { VpEnvList } from "@/bindings";
import { useVpEnvList } from "@/hooks/queries/use-vp";
import { queryClient } from "@/lib/query-client";
import { vpKeys } from "@/lib/query-keys";
import { useTauriQueryBridge } from "./use-tauri-query-bridge";

afterEach(async () => {
  // The bridge unlistens when it unmounts, one promise later, and that goes
  // through the mocked event plugin: the tree comes down first, the mock
  // after it.
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  // The bridge writes to the app's own client, a module singleton that
  // outlives the test.
  queryClient.clear();
});

/** What `vp env list --json` reports with Node 24.21.0 and these pnpm versions installed. */
function nodeAndPnpm(...pnpm: string[]): VpEnvList {
  return {
    node: [{ version: "24.21.0", default: true }],
    package_managers: {
      npm: [],
      pnpm: pnpm.map((version) => ({ version, default: false })),
      yarn: [],
      bun: [],
    },
  };
}

/**
 * The bridge as the app root mounts it, beside the query the JS page reads,
 * under the app's own client: the bridge invalidates that one, not the
 * client of the context. The list is seeded, and the client's stale time
 * keeps the mount from reading it. Every command the IPC answers is kept.
 */
function mountBridge(seed: VpEnvList, answers: VpEnvList[]) {
  const invoked: string[] = [];
  mockIPC(
    (cmd) => {
      invoked.push(cmd);
      return cmd === "vp_env_list" ? answers.shift() : null;
    },
    { shouldMockEvents: true },
  );
  queryClient.setQueryData(vpKeys.envList(), seed);
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );
  renderHook(
    () => {
      useTauriQueryBridge();
      useVpEnvList();
    },
    { wrapper },
  );
  return invoked;
}

describe("the vp:env-changed listener", () => {
  test("reads the installed versions once per event, and keeps the last read", async () => {
    const first = nodeAndPnpm("10.34.5");
    const second = nodeAndPnpm("10.34.5", "10.35.0");
    const invoked = mountBridge(nodeAndPnpm(), [first, second]);
    expect(invoked).toEqual([]);

    // One burst the debouncer released in two batches: the mock hands each
    // event to its listeners at once, so the second lands while the read the
    // first one started is still in flight.
    await act(async () => {
      void emit("vp:env-changed", null);
      expect(queryClient.isFetching()).toBe(1);
      await emit("vp:env-changed", null);
    });

    await waitFor(() => expect(queryClient.isFetching()).toBe(0));
    expect(invoked).toEqual(["vp_env_list", "vp_env_list"]);
    expect(queryClient.getQueryData<VpEnvList>(vpKeys.envList())).toEqual(second);
  });
});
