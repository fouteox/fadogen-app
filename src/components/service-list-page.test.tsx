import { afterEach, describe, expect, test } from "bun:test";
import { fireEvent, screen } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import {
  createMemoryHistory,
  createRootRoute,
  createRouter,
  RouterContextProvider,
} from "@tanstack/react-router";
import { Toaster, toast } from "sonner";
import type { AppError } from "@/bindings";
// The translator `main.tsx` initializes, which the mutation callbacks read
// outside the React tree.
import "@/i18n";
import { datastoreKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { SERVICE_CATEGORY, type ServiceVersionInfo } from "@/types";
import { ServiceListPage } from "./service-list-page";

const MARIADB: ServiceVersionInfo = {
  id: "mariadb-11",
  serviceType: "mariadb",
  category: "database",
  displayName: "MariaDB",
  major: "11",
  minor: "11.3.5",
  latestMinor: "11.3.6",
  updateAvailable: true,
  port: 3306,
  autoStart: true,
  status: "stopped",
  installedAt: "",
};

/** What `update_service` answers while a project is being generated. */
const GENERATION_REFUSAL: AppError = {
  kind: "invalidInput",
  message: "Invalid input: {{detail}}",
  args: { detail: "Cannot update a service while a project is being generated" },
};

afterEach(() => {
  // The mock runtime is global, and sonner hands a newly mounted toaster
  // the toasts still active: left standing, either would answer the next
  // test.
  clearMocks();
  toast.dismiss();
});

/**
 * The databases page as the app shows it: its lists seeded, next to the
 * toaster `main.tsx` mounts, with a router for its navigation hooks and a
 * mocked IPC whose update is refused.
 */
async function renderDatabases() {
  mockIPC((cmd) => {
    switch (cmd) {
      case "update_service":
        throw GENERATION_REFUSAL;
      case "list_databases":
        return [MARIADB];
      case "list_caches":
      case "get_available_services":
        return [];
      case "get_datastore_startup_errors":
        return {};
      default:
        return null;
    }
  });
  const client = testQueryClient();
  client.setQueryData(datastoreKeys.databases(), [MARIADB]);
  client.setQueryData(datastoreKeys.caches(), []);
  client.setQueryData(datastoreKeys.available(), []);
  client.setQueryData(datastoreKeys.startupErrors(), {});
  const router = createRouter({ routeTree: createRootRoute(), history: createMemoryHistory() });
  return renderWithProviders(
    <RouterContextProvider router={router}>
      <ServiceListPage
        category={SERVICE_CATEGORY.DATABASE}
        title="Databases"
        emptyIcon={null}
        emptyTitle="No database"
        emptyDescription=""
        detailRoute="/databases"
      />
      <Toaster />
    </RouterContextProvider>,
    { client },
  );
}

describe("an update launched from the list", () => {
  test("reads its refusal on the list", async () => {
    // The click can leave just before the generation event reaches the
    // front: the button is still offered, and the backend refuses.
    await renderDatabases();
    fireEvent.click(screen.getByTitle("Update"));
    expect(
      await screen.findByText(
        "Invalid input: Cannot update a service while a project is being generated",
      ),
    ).toBeTruthy();
  });
});
