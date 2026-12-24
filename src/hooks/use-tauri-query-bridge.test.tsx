import { afterEach, describe, expect, test } from "bun:test";
import type { ReactNode } from "react";
import { act, cleanup, render, renderHook, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider, useQuery, type QueryClient } from "@tanstack/react-query";
import {
  Outlet,
  RouterProvider,
  createMemoryHistory,
  createRootRouteWithContext,
  createRoute,
  createRouter,
} from "@tanstack/react-router";
import { emit } from "@tauri-apps/api/event";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands, type VpEnvList } from "@/bindings";
import { useVpEnvList } from "@/hooks/queries/use-vp";
import { datastoreQueries } from "@/lib/queries/datastore";
import { vpQueries } from "@/lib/queries/vp";
import { queryClient } from "@/lib/query-client";
import { vpKeys } from "@/lib/query-keys";
import { MARIADB } from "@/test/datastore";
import type { AvailableServiceVersion, ServiceVersionInfo } from "@/types";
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
 * keeps the mount from reading it. The history of the commands it sends is returned.
 */
function mountBridge(seed: VpEnvList, answers: VpEnvList[]) {
  const { calls } = mockCommands({
    vpEnvList: () => {
      const answer = answers.shift();
      if (!answer) throw new Error("the list was read more often than answered");
      return answer;
    },
  });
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
  return calls;
}

describe("the vp:env-changed listener", () => {
  test("reads the installed versions once per event, and keeps the last read", async () => {
    const first = nodeAndPnpm("10.34.5");
    const second = nodeAndPnpm("10.34.5", "10.35.0");
    const calls = mountBridge(nodeAndPnpm(), [first, second]);
    expect(calls).toEqual([]);

    // One burst the debouncer released in two batches: the mock hands each
    // event to its listeners at once, so the second lands while the read the
    // first one started is still in flight.
    await act(async () => {
      void emit("vp:env-changed", null);
      expect(queryClient.isFetching()).toBe(1);
      await emit("vp:env-changed", null);
    });

    await waitFor(() => expect(queryClient.isFetching()).toBe(0));
    expect(calls.map(({ command }) => command)).toEqual(["vpEnvList", "vpEnvList"]);
    expect(queryClient.getQueryData<VpEnvList>(vpKeys.envList())).toEqual(second);
  });
});

/**
 * Holds every read of a command until the test answers it, in the order the
 * reads left: a read the test has not released is still in flight, whatever
 * the event does meanwhile. `read` is the handler to give to the command.
 */
function holdReads<T>() {
  const reads: ReturnType<typeof Promise.withResolvers<T>>[] = [];
  const read = () => {
    const pending = Promise.withResolvers<T>();
    reads.push(pending);
    return pending.promise;
  };
  return { reads, read };
}

const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
);

/** Lets the bridge's listeners register, one IPC call each. */
async function listenersRegistered() {
  await act(async () => {});
}

describe("an event that lands during a read", () => {
  test("reads the key again when the read in flight had no data yet", async () => {
    const { reads, read } = holdReads<VpEnvList>();
    mockCommands({ vpEnvList: read });
    const { result } = renderHook(
      () => {
        useTauriQueryBridge();
        return useVpEnvList();
      },
      { wrapper },
    );
    await listenersRegistered();
    await waitFor(() => expect(reads).toHaveLength(1));

    // vp installs pnpm while the page's first read is still in flight, and
    // that read answers what was installed before it.
    await act(() => emit("vp:env-changed", null));
    act(() => reads[0].resolve(nodeAndPnpm("10.34.5")));

    await waitFor(() => expect(reads).toHaveLength(2));
    act(() => reads[1].resolve(nodeAndPnpm("10.34.5", "10.35.0")));
    await waitFor(() => expect(result.current.data).toEqual(nodeAndPnpm("10.34.5", "10.35.0")));
  });

  test("reads once for an event that finds no read in flight", async () => {
    const { reads, read } = holdReads<VpEnvList>();
    mockCommands({ vpEnvList: read });
    queryClient.setQueryData(vpKeys.envList(), nodeAndPnpm());
    const { result } = renderHook(
      () => {
        useTauriQueryBridge();
        return useVpEnvList();
      },
      { wrapper },
    );
    await listenersRegistered();
    expect(reads).toHaveLength(0);

    await act(() => emit("vp:env-changed", null));
    await waitFor(() => expect(reads).toHaveLength(1));
    act(() => reads[0].resolve(nodeAndPnpm("10.34.5")));
    await waitFor(() => expect(result.current.data).toEqual(nodeAndPnpm("10.34.5")));

    await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
    expect(reads).toHaveLength(1);
  });

  test("holds on a listener other than vp's, through a direct invalidation", async () => {
    const { reads, read } = holdReads<ServiceVersionInfo[]>();
    mockCommands({ listDatabases: read });
    const { result } = renderHook(
      () => {
        useTauriQueryBridge();
        return useQuery(datastoreQueries.databases());
      },
      { wrapper },
    );
    await listenersRegistered();
    await waitFor(() => expect(reads).toHaveLength(1));

    // MariaDB settles into running while the list is read, and the read
    // answers it stopped.
    await act(() => emit("service:status-changed", { serviceId: MARIADB.id, status: "running" }));
    act(() => reads[0].resolve([MARIADB]));

    await waitFor(() => expect(reads).toHaveLength(2));
    act(() => reads[1].resolve([{ ...MARIADB, status: "running" }]));
    await waitFor(() => expect(result.current.data?.[0]?.status).toBe("running"));
  });

  test("offers a version again once its install failed", async () => {
    const offer = {
      serviceType: MARIADB.serviceType,
      category: MARIADB.category,
      displayName: MARIADB.displayName,
      major: MARIADB.major,
      latest: MARIADB.minor,
    };
    const { reads, read } = holdReads<AvailableServiceVersion[]>();
    mockCommands({ getAvailableServices: read });
    const { result } = renderHook(
      () => {
        useTauriQueryBridge();
        return useQuery(datastoreQueries.available());
      },
      { wrapper },
    );
    await listenersRegistered();
    await waitFor(() => expect(reads).toHaveLength(1));
    act(() => reads[0].resolve([{ ...offer, isInstalled: true }]));
    await waitFor(() => expect(result.current.data?.[0]?.isInstalled).toBe(true));

    await act(() => emit("service:status-changed", { serviceId: MARIADB.id, status: "error" }));

    await waitFor(() => expect(reads).toHaveLength(2));
    act(() => reads[1].resolve([{ ...offer, isInstalled: false }]));
    await waitFor(() => expect(result.current.data?.[0]?.isInstalled).toBe(false));
  });
});

/** The pnpm versions the JS page would list, as the probe reads them. */
function InstalledPnpm() {
  const { data } = useVpEnvList();
  const versions = data?.package_managers.pnpm.map((entry) => entry.version) ?? [];
  return <p>pnpm {versions.join(", ")}</p>;
}

/**
 * The app's router in miniature: the root mounts the bridge, and `/js`
 * awaits the installed versions in its loader as the JS page does, before
 * any component observes them. Its component is a probe of that list.
 */
function mountRouter() {
  const rootRoute = createRootRouteWithContext<{ queryClient: QueryClient }>()({
    component: () => {
      useTauriQueryBridge();
      return <Outlet />;
    },
  });
  const homeRoute = createRoute({
    getParentRoute: () => rootRoute,
    path: "/",
    component: () => <p>home</p>,
  });
  const jsRoute = createRoute({
    getParentRoute: () => rootRoute,
    path: "/js",
    loader: ({ context }) =>
      context.queryClient.query({ ...vpQueries.envList(), staleTime: "static" }),
    component: InstalledPnpm,
  });
  const router = createRouter({
    routeTree: rootRoute.addChildren([homeRoute, jsRoute]),
    history: createMemoryHistory(),
    context: { queryClient },
  });
  render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  return router;
}

describe("an event that lands during a loader's read", () => {
  test("the page mounted after the read shows the new state", async () => {
    const { reads, read } = holdReads<VpEnvList>();
    mockCommands({ vpEnvList: read });
    const router = mountRouter();
    await screen.findByText("home");
    await listenersRegistered();

    // The loader reads with no component observing the list yet.
    act(() => void router.navigate({ to: "/js" }));
    await waitFor(() => expect(reads).toHaveLength(1));
    await act(() => emit("vp:env-changed", null));
    act(() => reads[0].resolve(nodeAndPnpm("10.34.5")));

    // The page mounts on what the loader read, and reads again.
    await waitFor(() => expect(reads).toHaveLength(2));
    act(() => reads[1].resolve(nodeAndPnpm("10.34.5", "10.35.0")));
    expect(await screen.findByText("pnpm 10.34.5, 10.35.0")).toBeTruthy();
  });
});
