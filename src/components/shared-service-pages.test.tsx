import { withRouter } from "@/test/router";
import { afterEach, describe, expect, test } from "bun:test";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { NativeBuilds, ServiceCredentials } from "@/bindings";
import { modeKeys, singletonServiceKeys } from "@/lib/query-keys";
import { resetServiceOperations } from "@/test/datastore";
import { MACOS_BUILDS, WINDOWS_BUILDS, mockPlatform } from "@/test/platform";
import { renderWithProviders, testQueryClient } from "@/test/render";
import type { ServiceRunStatus } from "@/types";
import { garagePage } from "./garage-page";
import { typesensePage } from "./typesense-page";

let restorePlatform: (() => void) | null = null;

afterEach(async () => {
  // The logs unlisten when the page unmounts, one promise later, and that
  // goes through the mocked IPC: the tree comes down first, the mock after.
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  resetServiceOperations();
  restorePlatform?.();
  restorePlatform = null;
});

const CREDENTIALS: ServiceCredentials = { envVars: [], envString: "" };

const PAGES = [
  {
    name: "Garage",
    id: "garage",
    page: garagePage,
    emptyTitle: "Garage S3 Storage",
    config: {
      version: "2.1.0",
      archiveSha256: "a".repeat(64),
      s3Port: 3900,
      autoStart: true,
      isInitialized: true,
      rpcSecret: "secret",
      installedAt: "2026-09-25T00:00:00Z",
    },
  },
  {
    name: "Typesense",
    id: "typesense",
    page: typesensePage,
    emptyTitle: "Typesense Search Server",
    config: {
      version: "29.0",
      archiveSha256: "a".repeat(64),
      port: 8108,
      autoStart: true,
      installedAt: "2026-09-25T00:00:00Z",
    },
  },
] as const;

type Page = (typeof PAGES)[number];

/** `published` is the version the catalogue offers when it differs from
 *  the installed archive, the same version for a repackaged one. */
function statusOf(page: Page, status: ServiceRunStatus, published?: string) {
  return {
    status,
    startupError: null,
    config: status === "not_installed" ? null : page.config,
    latestVersion: published ?? null,
    updateAvailable: published !== undefined,
  };
}

/**
 * A shared service's page as its route renders it, on a platform whose name
 * says the opposite of the facts, its status seeded where the page reads it.
 * `builds` is what `get_native_builds` answers; facts handed as data are
 * also seeded, as a page opened a second time finds them, unless `cached`
 * names the facts an earlier read left in the cache.
 */
async function renderPage(
  page: Page,
  status: ServiceRunStatus,
  builds: NativeBuilds | Promise<NativeBuilds> | (() => never),
  {
    language = "en",
    cached,
    published,
  }: { language?: string; cached?: NativeBuilds; published?: string } = {},
) {
  const seeded =
    cached ?? (typeof builds === "object" && !(builds instanceof Promise) ? builds : undefined);
  restorePlatform = mockPlatform(seeded?.[page.id] === false ? "macos" : "windows");
  mockIPC((cmd) => {
    switch (cmd) {
      case "get_native_builds":
        return typeof builds === "function" ? builds() : builds;
      case `get_${page.id}_status`:
        return statusOf(page, status, published);
      case `get_${page.id}_credentials`:
        return CREDENTIALS;
      case `get_${page.id}_logs`:
        return [];
      default:
        return null;
    }
  });
  const client = testQueryClient();
  client.setQueryData(singletonServiceKeys[page.id](), statusOf(page, status, published));
  client.setQueryData(singletonServiceKeys.logs(page.id), []);
  client.setQueryData(singletonServiceKeys.credentials(page.id), CREDENTIALS);
  if (seeded) client.setQueryData(modeKeys.nativeBuilds(), seeded);
  const { Component } = page.page;
  await renderWithProviders(withRouter(<Component />), { client, language });
  return client;
}

const podNote = (page: Page) =>
  `${page.name} has no native build on this system: it runs in the pod of each project in Container mode that uses it.`;

/** Booleans rather than elements: a failed `expect` prints what it
 *  received, and a mounted element with its React fibers outlasts the
 *  `waitFor` it runs in. */
const shown = (text: string) => screen.queryByText(text) !== null;
const offered = (title: string) => screen.queryByTitle(title) !== null;

/** Whether the page says anything of where the service runs. */
function concludes(page: Page) {
  return offered("Install") || shown(page.emptyTitle) || shown(podNote(page));
}

describe.each([...PAGES])("the $name page", (page) => {
  test("where a native build is served, offers its install as today", async () => {
    await renderPage(page, "not_installed", MACOS_BUILDS);

    expect(screen.getByTitle("Install").hasAttribute("disabled")).toBe(false);
    expect(shown(page.emptyTitle)).toBe(true);
    expect(shown(podNote(page))).toBe(false);
  });

  test("where a native build is served, offers the gestures of a running service", async () => {
    await renderPage(page, "running", MACOS_BUILDS);

    expect(screen.getByTitle("Stop").hasAttribute("disabled")).toBe(false);
    expect(offered("Environment Variables")).toBe(true);
    expect(shown(podNote(page))).toBe(false);
  });

  test("where none is served, says it runs in the pods and offers no install", async () => {
    await renderPage(page, "not_installed", WINDOWS_BUILDS);

    expect(shown(podNote(page))).toBe(true);
    expect(offered("Install")).toBe(false);
    expect(shown(page.emptyTitle)).toBe(false);
    expect(offered("Environment Variables")).toBe(false);
  });

  test("where none is served, says in French where it runs", async () => {
    await renderPage(page, "not_installed", WINDOWS_BUILDS, { language: "fr" });

    expect(
      shown(
        `${page.name} n'a pas de version native sur ce système : il tourne dans le pod de chaque projet en mode conteneur qui l'utilise.`,
      ),
    ).toBe(true);
  });

  test("where none is served, offers no start and no block of variables", async () => {
    await renderPage(page, "stopped", WINDOWS_BUILDS);

    expect(shown(podNote(page))).toBe(true);
    expect(offered("Start")).toBe(false);
    expect(offered("Remove")).toBe(false);
    expect(offered("Environment Variables")).toBe(false);
  });

  test("concludes nothing while the facts are being read, then says what they say", async () => {
    const reading = Promise.withResolvers<NativeBuilds>();
    await renderPage(page, "not_installed", reading.promise);

    expect(concludes(page)).toBe(false);

    reading.resolve(WINDOWS_BUILDS);

    await waitFor(() => expect(shown(podNote(page))).toBe(true));
  });

  test("concludes nothing from facts that could not be read", async () => {
    const client = await renderPage(page, "not_installed", () => {
      throw { kind: "metadataUnavailable", message: "unavailable", args: {} };
    });

    await waitFor(() =>
      expect(client.getQueryState(modeKeys.nativeBuilds())?.status).toBe("error"),
    );
    expect(concludes(page)).toBe(false);
  });
});

describe.each([...PAGES])("the $name page, when the catalogue publishes an update", (page) => {
  test.each([
    ["en", "Package update available", "Update"],
    ["fr", "Mise à jour du paquet disponible", "Mettre à jour"],
  ])(
    "names a repackaged archive at the same version a package update in %s",
    async (language, label, action) => {
      const version = page.config.version;
      await renderPage(page, "running", MACOS_BUILDS, { language, published: version });

      expect(shown(label)).toBe(true);
      expect(offered(action)).toBe(true);
      expect(shown(`(${version} → ${version})`)).toBe(false);
    },
  );

  test("shows the version change for a newer release", async () => {
    const version = page.config.version;
    await renderPage(page, "running", MACOS_BUILDS, { published: "99.0" });

    expect(shown(`(${version} → 99.0)`)).toBe(true);
    expect(shown("Package update available")).toBe(false);
    expect(offered("Update")).toBe(true);
  });

  test("offers no update when the installed archive is the published one", async () => {
    await renderPage(page, "running", MACOS_BUILDS);

    expect(shown("Package update available")).toBe(false);
    expect(offered("Update")).toBe(false);
  });
});

describe.each([...PAGES])("the $name page, over facts an earlier read cached", (page) => {
  test("concludes nothing once reading them again failed", async () => {
    const client = await renderPage(
      page,
      "not_installed",
      () => {
        throw { kind: "metadataUnavailable", message: "unavailable", args: {} };
      },
      { cached: MACOS_BUILDS },
    );

    await waitFor(() =>
      expect(client.getQueryState(modeKeys.nativeBuilds())?.status).toBe("error"),
    );
    expect(concludes(page)).toBe(false);
  });

  test("closes its install dialog once the fresh facts say no native build is served", async () => {
    const reading = Promise.withResolvers<NativeBuilds>();
    await renderPage(page, "not_installed", reading.promise, { cached: MACOS_BUILDS });
    const dialogOpen = () => screen.queryByRole("dialog") !== null;

    await act(async () => {
      fireEvent.click(screen.getByTitle("Install"));
    });
    await waitFor(() => expect(dialogOpen()).toBe(true));
    reading.resolve(WINDOWS_BUILDS);

    await waitFor(() => expect(dialogOpen()).toBe(false));
  });

  test("closes its removal dialog once the fresh facts say no native build is served", async () => {
    const reading = Promise.withResolvers<NativeBuilds>();
    await renderPage(page, "stopped", reading.promise, { cached: MACOS_BUILDS });
    const dialogOpen = () => screen.queryByRole("dialog") !== null;

    await act(async () => {
      fireEvent.click(screen.getByTitle("Remove"));
    });
    await waitFor(() => expect(dialogOpen()).toBe(true));
    reading.resolve(WINDOWS_BUILDS);

    await waitFor(() => expect(dialogOpen()).toBe(false));
  });
});

describe("the loader of a shared service's page", () => {
  test("starts reading the facts without waiting for them", async () => {
    const reading = Promise.withResolvers<NativeBuilds>();
    mockIPC((cmd) => {
      if (cmd === "get_native_builds") return reading.promise;
      if (cmd === "get_garage_status") return statusOf(PAGES[0], "not_installed");
      return null;
    });
    const client = testQueryClient();

    await garagePage.loader({ context: { queryClient: client } });

    expect(client.getQueryState(modeKeys.nativeBuilds())?.fetchStatus).toBe("fetching");
    reading.resolve(MACOS_BUILDS);
    await waitFor(() =>
      expect(client.getQueryState(modeKeys.nativeBuilds())?.status).toBe("success"),
    );
  });
});
