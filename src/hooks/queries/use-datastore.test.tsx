import { afterEach, expect, test } from "bun:test";
import { act, cleanup, screen, waitFor } from "@testing-library/react";
import { emit } from "@tauri-apps/api/event";
import { clearMocks } from "@tauri-apps/api/mocks";
import { Toaster, toast } from "sonner";
import { mockCommands } from "@/bindings";
import "@/i18n";
import { useTauriQueryBridge } from "@/hooks/use-tauri-query-bridge";
import { queryClient } from "@/lib/query-client";
import { MARIADB, resetServiceOperations } from "@/test/datastore";
import { renderWithProviders } from "@/test/render";
import type { AvailableServiceVersion, ServiceVersionInfo } from "@/types";
import { useDatastore } from "./use-datastore";

afterEach(async () => {
  // The bridge unlistens one promise after it unmounts, through the mocked
  // event plugin: the tree comes down first, the mock after it.
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  toast.dismiss();
  resetServiceOperations();
  queryClient.clear();
});

const OFFERED: AvailableServiceVersion = {
  serviceType: "mariadb",
  category: "database",
  displayName: "MariaDB",
  major: "11",
  latest: "11.3.5",
  isInstalled: false,
};

/** What a page reads of the datastores, beside the bridge of the app root. */
function Probe() {
  useTauriQueryBridge();
  const { databases, isAnyOperating, install } = useDatastore();
  return (
    <>
      <p>{databases.map((s) => `${s.displayName} ${s.major} ${s.status}`).join(", ") || "none"}</p>
      <p>{isAnyOperating ? "busy" : "idle"}</p>
      <button onClick={() => install(OFFERED, 3306, true)}>Install</button>
      <Toaster />
    </>
  );
}

/** A backend whose list names the install it runs, as the app's does. */
async function mountProbe() {
  let listed: ServiceVersionInfo[] = [];
  const installed = Promise.withResolvers<ServiceVersionInfo>();
  const start = () => {
    listed = [{ ...MARIADB, status: "requested" }];
    void emit("service:install-phase", { serviceId: MARIADB.id, phase: "requested" });
    return installed.promise;
  };
  mockCommands({
    listDatabases: () => listed,
    listCaches: () => [],
    getAvailableServices: () => [OFFERED],
    getDatastoreStartupErrors: () => ({}),
    installService: start,
  });
  await renderWithProviders(<Probe />, { client: queryClient });
  await screen.findByText("none");
  return {
    start,
    end: (rows: ServiceVersionInfo[]) => {
      listed = rows;
    },
    installed,
  };
}

test("an install shows for as long as the backend runs it, whoever started it", async () => {
  const backend = await mountProbe();

  // A new project's prerequisites start an install without this page.
  await act(async () => void backend.start());
  await screen.findByText("MariaDB 11 requested");
  expect(screen.queryByText("busy") !== null).toBe(true);

  // Another tool ends its own install, and every list is read again.
  await act(() => emit("service:install-complete", { serviceId: "php" }));
  await waitFor(() => expect(queryClient.isFetching()).toBe(0));
  expect(screen.queryByText("MariaDB 11 requested") !== null).toBe(true);

  backend.end([MARIADB]);
  await act(() => emit("service:install-complete", { serviceId: MARIADB.id }));
  await screen.findByText("MariaDB 11 stopped");
  expect(screen.queryByText("idle") !== null).toBe(true);
});

test("a failed install leaves the list and says why there", async () => {
  const backend = await mountProbe();
  await act(async () => screen.getByRole("button", { name: "Install" }).click());
  await screen.findByText("MariaDB 11 requested");

  backend.end([]);
  await act(async () => backend.installed.reject(new Error("no space left")));

  await screen.findByText("no space left");
  await screen.findByText("none");
  expect(screen.queryByText("idle") !== null).toBe(true);
});
