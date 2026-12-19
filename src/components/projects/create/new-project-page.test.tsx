import { afterEach, describe, expect, test } from "bun:test";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import {
  createMemoryHistory,
  createRootRoute,
  createRouter,
  RouterContextProvider,
} from "@tanstack/react-router";
import { Toaster, toast } from "sonner";
import { events, mockCommands, type AvailableServiceVersion } from "@/bindings";
import { MARIADB } from "@/test/datastore";
import { chooseOption } from "@/test/select";
import type { AppError, VpEnvList, WatchedDirectory } from "@/bindings";
import type { PhpVersion } from "@/types";
// The translator `main.tsx` initializes, which the mutation callbacks read
// outside the React tree.
import i18n from "@/i18n";
import { datastoreKeys, modeKeys, phpKeys, vpKeys, watchedDirectoryKeys } from "@/lib/query-keys";
import { MACOS_BUILDS, mockPlatform } from "@/test/platform";
import { sent } from "@/test/calls";
import { mockPlugins } from "@/test/plugins";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { SETTINGS } from "@/test/settings";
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
 * mocked backend whose generation is refused.
 */
async function renderCreationForm(
  language = "fr",
  pending?: Promise<never>,
  phpVersions = [PHP_84],
) {
  const destinations: unknown[] = [];
  restorePlatform = mockPlatform("macos");
  const nameCheck = Promise.withResolvers<boolean>();
  const cliSubmitted = Promise.withResolvers<void>();
  const generate = () => {
    if (pending) return pending;
    throw SERVICE_CHANGE_REFUSAL;
  };
  const backend = mockCommands({
    checkProjectNameAvailable: () => nameCheck.promise,
    // Read again at every form, whatever the cache holds.
    getNativeBuilds: () => MACOS_BUILDS,
    getSettings: () => SETTINGS,
    createSymfonyProject: generate,
    createLaravelProject: generate,
    createLaravelCliProject: () => {
      cliSubmitted.resolve();
      return generate();
    },
  });
  mockPlugins({ "plugin:opener|open_url": (args) => void destinations.push(args) });
  const requests = () => [
    ...sent(backend.calls, "createSymfonyProject"),
    ...sent(backend.calls, "createLaravelProject"),
  ];
  const invoked = () => backend.calls.map(({ command }) => command);
  const client = testQueryClient();
  client.setQueryData(phpKeys.versions(), phpVersions);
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
    { client, language },
  );
  const cliRequests = () => sent(backend.calls, "createLaravelCliProject");
  return {
    client,
    invoked,
    requests,
    cliRequests,
    cliSubmitted: cliSubmitted.promise,
    destinations,
    answerNameCheck: nameCheck.resolve,
  };
}

async function selectDirectory() {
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
}

describe("a generation launched while a database changes", () => {
  test("reads its refusal on the creation form, in the language of the app", async () => {
    // In English an untranslated kind would still show the backend's own
    // sentence: French tells the translated refusal apart.
    await i18n.changeLanguage("fr");
    const { invoked, answerNameCheck } = await renderCreationForm();

    await selectDirectory();
    fireEvent.change(screen.getByPlaceholderText("my-awesome-project"), {
      target: { value: "blog" },
    });
    // The name is checked over IPC after a debounce, and the form refuses to
    // submit while it is: the button leaves until the answer comes.
    const create = screen.getByTitle("Créer");
    await waitFor(() => expect(invoked()).toContain("checkProjectNameAvailable"));
    await waitFor(() => expect(create.hasAttribute("disabled")).toBe(true));
    fireEvent.click(document.querySelector('[data-slot="input-group-addon"]')!);
    expect(document.activeElement === screen.getByPlaceholderText("my-awesome-project")).toBe(true);
    answerNameCheck(true);
    await waitFor(() => expect(create.hasAttribute("disabled")).toBe(false));
    fireEvent.click(create);

    expect(
      await screen.findByText(
        "Une base est en cours de mise à jour, de reconfiguration, d'arrêt ou de retrait ; réessayez quand elle aura fini",
      ),
    ).toBeTruthy();
    expect(invoked()).toContain("createLaravelProject");
    // The refusal comes back to the form the gesture was made on.
    await waitFor(() => expect(screen.getByPlaceholderText("my-awesome-project")).toBeTruthy());
  });
});

test("an empty submission focuses the directory and keeps the selected framework", async () => {
  const { invoked } = await renderCreationForm();
  const symfony = screen.getByRole("radio", { name: /^Symfony/ }) as HTMLInputElement;
  fireEvent.click(symfony);
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Créer" }));
  });
  await waitFor(() => expect(document.activeElement?.id).toBe("directory"));
  expect(document.activeElement?.getAttribute("aria-describedby")).toBe("directory-error");
  expect(symfony.checked).toBe(true);
  expect(invoked()).not.toContain("createSymfonyProject");
});

test("removing the selected directory clears the destination and retains the project name", async () => {
  const { client, invoked, answerNameCheck } = await renderCreationForm();
  await selectDirectory();
  fireEvent.change(screen.getByPlaceholderText("my-awesome-project"), {
    target: { value: "atlas" },
  });
  answerNameCheck(true);
  await act(async () => {
    client.setQueryData(watchedDirectoryKeys.list(), []);
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
  await waitFor(() => expect(document.getElementById("directory")?.tagName).toBe("BUTTON"));
  const manage = screen.getByRole("button", { name: "Gérer les répertoires" });
  const create = screen.getByRole("button", { name: "Créer" });
  await waitFor(() => expect(create.hasAttribute("disabled")).toBe(false));
  await act(async () => {
    fireEvent.click(create);
  });
  await waitFor(() => expect(manage.getAttribute("aria-invalid")).toBe("true"));
  expect(screen.getByDisplayValue("atlas")).toBeTruthy();
  expect(invoked()).not.toContain("createLaravelProject");
});

function choose(name: string, value: string) {
  const input = document.querySelector<HTMLInputElement>(
    `input[type="radio"][name="${name}"][value="${value}"]`,
  );
  if (!input) throw new Error(name + " missing " + value);
  expect(input.disabled).toBe(false);
  fireEvent.click(input);
  expect(input.checked).toBe(true);
  expect(input.closest('[role="radiogroup"]')?.querySelectorAll(":checked").length).toBe(1);
}
test("creation choices switch frameworks, constrain dependent options and allow all installed managers", async () => {
  const { client, destinations } = await renderCreationForm("en");
  const managers = () => [
    ...document.querySelectorAll<HTMLInputElement>('input[name="jsPackageManager"]'),
  ];
  expect(managers().map((i) => i.disabled)).toEqual([true, true, true, true]);
  const versions: VpEnvList = { ...NO_VP_VERSIONS, node: [{ version: "22.0.0", default: true }] };
  await act(async () => {
    client.setQueryData(vpKeys.envList(), versions);
  });
  await waitFor(() => expect(managers()[0].disabled).toBe(false));
  choose("framework", "symfony");
  for (const v of ["api", "microservice", "webapp"]) choose("symfonyProjectType", v);
  choose("framework", "laravel");
  for (const v of ["container", "native"]) choose("mode", v);
  for (const v of ["mysql", "mariadb", "postgresql", "sqlite"]) choose("database", v);
  for (const v of ["react", "vue", "custom"]) choose("starterKit", v);
  fireEvent.change(screen.getByLabelText("Custom Repository"), { target: { value: "acme/demo" } });
  expect(screen.getByDisplayValue("acme/demo").tagName).toBe("INPUT");
  choose("starterKit", "none");
  expect(screen.queryByLabelText("Custom Repository") === null).toBe(true);
  choose("starterKit", "livewire");
  const volt = screen.getByRole("checkbox", { name: /^Volt/ }) as HTMLInputElement;
  fireEvent.click(volt);
  expect(volt.checked).toBe(true);
  choose("authentication", "workos");
  expect(screen.queryByRole("checkbox", { name: /^Volt/ }) === null).toBe(true);
  choose("authentication", "native");
  for (const v of ["phpunit", "pest"]) choose("testingFramework", v);
  for (const v of ["pnpm", "yarn", "bun", "npm"]) choose("jsPackageManager", v);
  const section = screen.getByText("Optional Features").closest("summary")!;
  fireEvent.click(section);
  expect(section.closest("details")?.open).toBe(true);
  choose("queueService", "native");
  for (const v of ["redis", "valkey", "database"]) choose("queueBackend", v);
  choose("queueService", "horizon");
  expect(document.querySelector('input[name="queueBackend"]:checked')?.getAttribute("value")).toBe(
    "valkey",
  );
  for (const name of ["Task Scheduler", "Reverb", "Octane", "Scout", "S3 Storage"]) {
    const input = screen.getByRole("checkbox", {
      name: new RegExp("^" + name),
    }) as HTMLInputElement;
    const initial = input.checked;
    fireEvent.click(input);
    expect(input.checked).toBe(!initial);
    fireEvent.click(input);
    expect(input.checked).toBe(initial);
  }
  const docs = screen.getAllByRole("button", { name: /Open documentation/ });
  expect(
    screen.getByRole("button", { name: "Open documentation Scout" }).closest("label") === null,
  ).toBe(true);
  const before = [...document.querySelectorAll("input:checked")];
  for (const link of docs) fireEvent.click(link);
  expect(destinations.length).toBe(docs.length);
  expect(destinations).toContainEqual(
    expect.objectContaining({ url: "https://laravel.com/docs/scout" }),
  );
  expect(destinations).toContainEqual(expect.objectContaining({ url: "https://laravel.com/docs" }));
  expect(
    [...document.querySelectorAll("input:checked")].every((item, i) => before[i] === item),
  ).toBe(true);
  choose("queueService", "none");
  expect(document.querySelector('input[name="queueBackend"]') === null).toBe(true);
});
test("Symfony generation reports progress, exposes logs after failure and ignores late progress", async () => {
  const pending = Promise.withResolvers<never>();
  const { client, requests, answerNameCheck } = await renderCreationForm("en", pending.promise);
  const other: PhpVersion = { ...PHP_84, version: "8.3", short: "83", is_default: false };
  await act(async () => {
    client.setQueryData(phpKeys.versions(), [PHP_84, other]);
  });
  choose("framework", "symfony");
  choose("symfonyProjectType", "api");
  await chooseOption("Directory", /Sites/);
  await chooseOption("PHP Version", /8.3/);
  fireEvent.change(screen.getByPlaceholderText("my-awesome-project"), {
    target: { value: "sample" },
  });
  answerNameCheck(true);
  const create = screen.getByTitle("Create");
  await waitFor(() => expect(create.hasAttribute("disabled")).toBe(false));
  fireEvent.click(create);
  await waitFor(() => expect(requests()).toHaveLength(1));
  expect(requests()[0]).toMatchObject({
    request: { projectType: "api", projectName: "sample", phpVersion: "8.3" },
  });
  const progress = { step: "creatingDatabase", progress: 50, currentStep: 2, totalSteps: 4 };
  await act(async () => {
    await events.projectGenerationProgress.emit(progress);
    await events.projectGenerationLog.emit({ line: "sample build line" });
  });
  expect(screen.getByRole("status").textContent).toContain("Creating database");
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("50");
  fireEvent.click(screen.getByRole("button", { name: "Show logs" }));
  expect(screen.getByText("sample build line").textContent).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Hide logs" }));
  expect(screen.queryByText("sample build line") === null).toBe(true);
  pending.reject(SERVICE_CHANGE_REFUSAL);
  await screen.findByRole("alert");
  const summary = screen.getByText("Build output");
  expect(summary.closest("details")?.open).toBe(true);
  fireEvent.click(summary);
  expect(summary.closest("details")?.open).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(screen.queryByRole("alert") === null).toBe(true);
  await act(async () => {
    await events.projectGenerationProgress.emit(progress);
  });
  expect(screen.queryByDisplayValue("sample") !== null).toBe(true);
});

test.each(["Download latest", "Use installed"])(
  "a cancelled prerequisite can be reopened to choose %s",
  async (action) => {
    const { client, requests, answerNameCheck } = await renderCreationForm("en");
    const latest: AvailableServiceVersion = {
      serviceType: "mariadb",
      category: "database",
      displayName: "MariaDB",
      major: "12",
      latest: "12.1",
      isInstalled: false,
    };
    await act(async () => {
      client.setQueryData(datastoreKeys.available(), [latest]);
      client.setQueryData(datastoreKeys.databases(), [
        MARIADB,
        { ...MARIADB, id: "ten", major: "10" },
      ]);
    });
    await chooseOption("Directory", /Sites/);
    choose("database", "mariadb");
    fireEvent.change(screen.getByLabelText("Project Name"), { target: { value: "sample" } });
    answerNameCheck(true);
    const create = screen.getByTitle("Create");
    const press = async () => {
      await waitFor(() => expect(create.hasAttribute("disabled")).toBe(false));
      await act(async () => {
        fireEvent.click(create);
      });
      // Let the dialog focus its version picker after the form submission settles.
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 0));
      });
      await screen.findByRole("dialog");
    };
    await press();
    expect(screen.getByRole("button", { name: "Use installed" }).hasAttribute("disabled")).toBe(
      true,
    );
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    });
    await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
    expect(requests()).toHaveLength(0);
    await press();
    if (action === "Use installed") await chooseOption("Select version MariaDB", /MariaDB 10/);
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: action }));
    });
    await waitFor(() => expect(requests()).toHaveLength(1));
    const choice =
      action === "Use installed" ? { start: { service_id: "ten" } } : { install: { major: "12" } };
    expect(requests()[0]).toMatchObject({
      request: {
        database: "mariadb",
        outdatedDatastoreChoices: { datastores: [{ serviceType: "mariadb", action: choice }] },
      },
    });
    await screen.findByRole("alert");
  },
);

test("the directory manager opens with or without watched folders", async () => {
  const { client } = await renderCreationForm("en");
  for (const empty of [false, true]) {
    if (empty) {
      await act(async () => {
        client.setQueryData(watchedDirectoryKeys.list(), []);
      });
      await waitFor(() => expect(document.getElementById("directory")?.tagName).toBe("BUTTON"));
    }
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Manage Directories" }));
    });
    const dialog = await screen.findByRole("dialog");
    expect(dialog.textContent).toContain(empty ? "No watched directories" : SITES.path);
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Close" }));
    });
    await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  }
});

for (const language of ["rust", "go"] as const) {
  test(`${language} submits without PHP or hidden Laravel options`, async () => {
    const { invoked, cliRequests, answerNameCheck } = await renderCreationForm("fr", undefined, []);
    choose("database", "mariadb");
    choose("starterKit", "custom");
    choose("queueService", "horizon");
    choose("framework", language);
    expect(screen.getByText(`laravel new <name> --${language}`)).toBeTruthy();
    for (const field of ["database", "mode", "starterKit", "queueService", "phpVersion"]) {
      expect(document.querySelector(`[name="${field}"]`)).toBeNull();
    }
    await selectDirectory();
    fireEvent.change(screen.getByPlaceholderText("my-awesome-project"), {
      target: { value: "blog" },
    });
    await waitFor(() => expect(invoked()).toContain("checkProjectNameAvailable"));
    answerNameCheck(true);
    const create = screen.getByTitle("Créer");
    await waitFor(() => expect(create.hasAttribute("disabled")).toBe(false));
    fireEvent.click(create);
    await waitFor(() => expect(cliRequests()).toHaveLength(1));
    expect(cliRequests()[0]).toEqual({
      request: {
        directory: SITES.id,
        projectName: "blog",
        language,
      },
    });
    expect(invoked()).not.toContain("createLaravelProject");
    expect(invoked()).not.toContain("createSymfonyProject");
  });
}

test("Laravel CLI exposes every PHP choice, clears hidden fields and submits the final selection", async () => {
  const { invoked, cliRequests, answerNameCheck } = await renderCreationForm();
  choose("database", "mysql");
  choose("starterKit", "custom");
  choose("generator", "cli");
  expect(document.querySelector('[name="mode"]')).toBeNull();
  for (const value of ["sqlite", "mysql", "mariadb", "pgsql", "default", "sqlsrv"])
    choose("cliDatabase", value);
  for (const value of ["react", "vue", "livewire", "svelte", "none", "custom"])
    choose("cliStarter", value);
  fireEvent.change(screen.getByPlaceholderText("vendor/package"), {
    target: { value: "acme/kit" },
  });
  choose("cliStarter", "livewire");
  fireEvent.click(screen.getByText("--livewire-class-components"));
  choose("cliStarter", "svelte");
  expect(screen.queryByText("--livewire-class-components")).toBeNull();
  for (const value of ["workos", "native", "none"]) choose("cliAuthentication", value);
  fireEvent.click(screen.getByText("--teams"));
  for (const value of ["pest", "default", "phpunit"]) choose("cliTesting", value);
  for (const value of ["npm", "default", "no-node"]) choose("cliNode", value);
  for (const value of ["no-boost", "default", "boost"]) choose("cliBoost", value);
  await selectDirectory();
  fireEvent.change(screen.getByPlaceholderText("my-awesome-project"), {
    target: { value: "shop" },
  });
  await waitFor(() => expect(invoked()).toContain("checkProjectNameAvailable"));
  answerNameCheck(true);
  const create = screen.getByTitle("Créer");
  await waitFor(() => expect(create.hasAttribute("disabled")).toBe(false));
  fireEvent.click(create);
  await waitFor(() => expect(cliRequests()).toHaveLength(1));
  expect(cliRequests()[0]).toEqual({
    request: {
      directory: SITES.id,
      projectName: "shop",
      language: "php",
      php: {
        version: "8.4",
        database: "sqlsrv",
        starter: "svelte",
        package: "",
        authentication: "none",
        teams: true,
        classComponents: false,
        testing: "phpunit",
        node: "no-node",
        boost: "boost",
        force: false,
      },
    },
  });
});

test("the PHP force decision does not follow a new destination or language", async () => {
  const { answerNameCheck } = await renderCreationForm("en");
  choose("generator", "cli");
  const force = () =>
    screen.getByRole("checkbox", { name: /^Replace existing directory/ }) as HTMLInputElement;
  fireEvent.click(force());
  expect(force().checked).toBe(true);
  fireEvent.change(screen.getByPlaceholderText("my-awesome-project"), {
    target: { value: "another" },
  });
  await waitFor(() => expect(force().checked).toBe(false));
  fireEvent.click(force());
  choose("framework", "go");
  expect(screen.queryByText("--force")).toBeNull();
  choose("framework", "laravel");
  expect(force().checked).toBe(false);
  answerNameCheck(true);
  await waitFor(() => expect(screen.getByTitle("Create").hasAttribute("disabled")).toBe(false));
});

test("an occupied PHP destination needs explicit replacement before submission", async () => {
  const { invoked, cliRequests, cliSubmitted, answerNameCheck } = await renderCreationForm();
  choose("generator", "cli");
  await selectDirectory();
  const name = screen.getByPlaceholderText("my-awesome-project");
  fireEvent.change(name, { target: { value: "blog" } });
  await waitFor(() => expect(invoked()).toContain("checkProjectNameAvailable"));
  await act(async () => answerNameCheck(false));
  await waitFor(() => expect(name.getAttribute("aria-invalid")).toBe("true"));
  expect(cliRequests()).toHaveLength(0);
  await act(async () => {
    fireEvent.click(screen.getByText("--force"));
  });
  await waitFor(() => expect(name.getAttribute("aria-invalid")).not.toBe("true"));
  const create = screen.getByTitle("Créer");
  await waitFor(() => expect(create.hasAttribute("disabled")).toBe(false));
  await act(async () => {
    fireEvent.click(create);
    await cliSubmitted;
  });
  await screen.findByRole("alert");
  expect(cliRequests()).toHaveLength(1);
  expect(cliRequests()[0]).toMatchObject({
    request: {
      projectName: "blog",
      language: "php",
      php: { force: true },
    },
  });
});

for (const language of ["rust", "go", "php"] as const) {
  test(`${language} combines the official installer with Fadogen services`, async () => {
    const php = language === "php";
    const { invoked, cliRequests, cliSubmitted, answerNameCheck } = await renderCreationForm(
      "fr",
      undefined,
      php ? [PHP_84] : [],
    );
    if (php) {
      choose("generator", "cli");
      choose("cliStarter", "react");
      choose("cliDatabase", "pgsql");
      choose("cliTesting", "pest");
    } else choose("framework", language);
    const enable = () => fireEvent.click(screen.getByText("Configurer les services avec Fadogen"));
    enable();
    if (php) {
      choose("extra.mode", "container");
      fireEvent.click(screen.getByText("Octane"));
      choose("extra.cacheStore", "octane");
    } else {
      expect(document.querySelector('[name="extra.mode"]')).toBeNull();
      for (const value of ["mysql", "sqlite", "postgresql", "mariadb"])
        choose("extra.database", value);
      fireEvent.click(screen.getByText("Inertia SSR"));
      choose("extra.runtime", "direct");
      choose("extra.runtime", "release");
      choose("extra.sms", "telnyx");
      choose("extra.cacheStore", "memory");
    }
    choose("extra.queueConnection", "redis");
    if (php) fireEvent.click(screen.getByText("Horizon"));
    fireEvent.click(screen.getByText("Valkey"));
    fireEvent.click(screen.getByText("Task Scheduler"));
    choose("extra.broadcast", "reverb");
    choose("extra.disk", "garage");
    choose("extra.search", "typesense");
    fireEvent.click(screen.getByText(php ? "SCOUT_QUEUE=true" : "SEARCH_QUEUE=true"));
    fireEvent.click(screen.getByText("SESSION_ENCRYPT=true"));
    choose("extra.logChannel", "daily");
    choose("extra.sessionDriver", "file");
    choose("extra.mailer", "log");
    enable();
    expect(document.querySelector('[name="extra.queueConnection"]')).toBeNull();
    enable();
    await selectDirectory();
    fireEvent.change(screen.getByPlaceholderText("my-awesome-project"), {
      target: { value: "shop" },
    });
    await waitFor(() => expect(invoked()).toContain("checkProjectNameAvailable"));
    answerNameCheck(true);
    const create = screen.getByTitle("Créer");
    await waitFor(() => expect(create.hasAttribute("disabled")).toBe(false));
    await act(async () => {
      fireEvent.click(create);
      await cliSubmitted;
    });
    expect(cliRequests()).toEqual([
      {
        request: {
          directory: SITES.id,
          projectName: "shop",
          language,
          ...(php
            ? {
                php: expect.objectContaining({
                  database: "pgsql",
                  starter: "react",
                  testing: "pest",
                }),
              }
            : {}),
          extensions: {
            mode: php ? "container" : "native",
            ...(php ? {} : { database: "mariadb" }),
            queueConnection: "redis",
            valkey: true,
            horizon: php,
            octane: php,
            ssr: !php,
            encryptSessions: true,
            queueSearch: true,
            logChannel: "daily",
            ...(php ? {} : { runtime: "release", sms: "telnyx" }),
            scheduler: true,
            broadcast: "reverb",
            search: "typesense",
            disk: "garage",
            mailer: "log",
            sessionDriver: "file",
            cacheStore: php ? "octane" : "memory",
          },
        },
      },
    ]);
  });
}

test("changing languages clears enabled extensions and hidden service selections", async () => {
  await renderCreationForm("en");
  choose("framework", "rust");
  fireEvent.click(screen.getByText("Configure services with Fadogen"));
  choose("extra.queueConnection", "cloud");
  choose("framework", "go");
  expect(document.querySelector('[name="extra.queueConnection"]')).toBeNull();
  fireEvent.click(screen.getByText("Configure services with Fadogen"));
  expect(
    document.querySelector<HTMLInputElement>('[name="extra.queueConnection"]:checked')?.value,
  ).toBe("default");
});
