import { afterEach, describe, expect, test } from "bun:test";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import {
  createMemoryHistory,
  createRootRoute,
  createRouter,
  RouterContextProvider,
} from "@tanstack/react-router";
import { Toaster, toast } from "sonner";
import type { AppError, PhpVersion, VpEnvList, WatchedDirectory } from "@/bindings";
// The translator `main.tsx` initializes, which the mutation callbacks read
// outside the React tree.
import i18n from "@/i18n";
import { datastoreKeys, modeKeys, phpKeys, vpKeys, watchedDirectoryKeys } from "@/lib/query-keys";
import { MACOS_BUILDS, mockPlatform } from "@/test/platform";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { NewProjectPage } from "./new-project-page";

/** What `create_laravel_project` answers while a database is being updated. */
const SERVICE_CHANGE_REFUSAL: AppError = {
  kind: "serviceChangeInProgress",
  message:
    "A database is being updated, reconfigured, stopped or removed; try again when it finishes",
  args: {},
};

const SITES: WatchedDirectory = { id: "sites", path: "/Users/test/Sites", created_at: "" };

const PHP_84: PhpVersion = {
  version: "8.4",
  short: "84",
  is_default: true,
  is_installed: true,
  fpm_status: "stopped",
  installed_patch: "8.4.17",
  latest_patch: "8.4.17",
  update_available: false,
};

const NO_VP_VERSIONS: VpEnvList = {
  node: [],
  package_managers: { npm: [], pnpm: [], yarn: [], bun: [] },
};

let restorePlatform = () => {};

afterEach(async () => {
  // The page unlistens its generation events when it unmounts, one promise
  // later, through the mocked event plugin: the tree comes down first, the
  // mock after it.
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  // The mock runtime is global, sonner hands a newly mounted toaster the
  // toasts still active, and the translator and the platform outlive a
  // test: left standing, any of them would answer the next test.
  restorePlatform();
  clearMocks();
  toast.dismiss();
  await i18n.changeLanguage("en");
});

/**
 * The creation form as the app shows it: its lists seeded, next to the
 * toaster `main.tsx` mounts, with a router for its navigation hooks and a
 * mocked IPC whose generation is refused.
 */
async function renderCreationForm() {
  restorePlatform = mockPlatform("macos");
  const invoked: string[] = [];
  const nameCheck = Promise.withResolvers<boolean>();
  mockIPC(
    (cmd) => {
      invoked.push(cmd);
      switch (cmd) {
        case "check_project_name_available":
          return nameCheck.promise;
        // Read again at every form, whatever the cache holds.
        case "get_native_builds":
          return MACOS_BUILDS;
        case "create_laravel_project":
          throw SERVICE_CHANGE_REFUSAL;
        default:
          return null;
      }
    },
    { shouldMockEvents: true },
  );
  const client = testQueryClient();
  client.setQueryData(phpKeys.versions(), [PHP_84]);
  client.setQueryData(vpKeys.envList(), NO_VP_VERSIONS);
  client.setQueryData(watchedDirectoryKeys.list(), [SITES]);
  client.setQueryData(datastoreKeys.databases(), []);
  client.setQueryData(datastoreKeys.caches(), []);
  client.setQueryData(datastoreKeys.available(), []);
  client.setQueryData(modeKeys.nativeBuilds(), MACOS_BUILDS);
  const router = createRouter({ routeTree: createRootRoute(), history: createMemoryHistory() });
  await renderWithProviders(
    <RouterContextProvider router={router}>
      <NewProjectPage />
      <Toaster />
    </RouterContextProvider>,
    { client, language: "fr" },
  );
  return { invoked, answerNameCheck: nameCheck.resolve };
}

describe("a generation launched while a database changes", () => {
  test("reads its refusal on the creation form, in the language of the app", async () => {
    // In English an untranslated kind would still show the backend's own
    // sentence: French tells the translated refusal apart.
    await i18n.changeLanguage("fr");
    const { invoked, answerNameCheck } = await renderCreationForm();

    // The popup positions itself in a promise of its own, settled here.
    await act(async () => {
      fireEvent.click(screen.getByRole("combobox", { name: "Répertoire" }));
    });
    // Base UI only commits a mouse click that started on the item itself.
    const option = await screen.findByRole("option", { name: SITES.path });
    await act(async () => {
      fireEvent.pointerDown(option, { pointerType: "mouse" });
      fireEvent.click(option, { detail: 1 });
    });
    fireEvent.change(screen.getByPlaceholderText("my-awesome-project"), {
      target: { value: "blog" },
    });
    // The name is checked over IPC after a debounce, and the form refuses to
    // submit while it is: the button leaves until the answer comes.
    const create = screen.getByTitle("Créer");
    await waitFor(() => expect(invoked).toContain("check_project_name_available"));
    await waitFor(() => expect(create.hasAttribute("disabled")).toBe(true));
    answerNameCheck(true);
    await waitFor(() => expect(create.hasAttribute("disabled")).toBe(false));
    fireEvent.click(create);

    expect(
      await screen.findByText(
        "Une base est en cours de mise à jour, de reconfiguration, d'arrêt ou de retrait ; réessayez quand elle aura fini",
      ),
    ).toBeTruthy();
    expect(invoked).toContain("create_laravel_project");
    // The refusal comes back to the form the gesture was made on.
    await waitFor(() => expect(screen.getByPlaceholderText("my-awesome-project")).toBeTruthy());
  });
});
