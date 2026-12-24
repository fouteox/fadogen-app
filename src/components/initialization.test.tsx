import { afterEach, beforeEach, expect, spyOn, test } from "bun:test";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockWindows } from "@tauri-apps/api/mocks";
import {
  createRootRoute,
  createRouter,
  createMemoryHistory,
  RouterContextProvider,
} from "@tanstack/react-router";
import { mockCommands } from "@/bindings";
import i18n from "@/i18n";
import { useUpdaterStore } from "@/stores/updater";
import { useThemeStore } from "@/stores/theme";
import { sent } from "@/test/calls";
import { mockPlatform } from "@/test/platform";
import { mockPlugins } from "@/test/plugins";
import { renderWithProviders } from "@/test/render";
import { SETTINGS } from "@/test/settings";
import { Toaster, toast } from "sonner";
import type { PkiStatus } from "@/types";
import { settingsKeys } from "@/lib/query-keys";
import { ErrorFallback } from "./error-fallback";
import { StoreInitializer } from "./store-initializer";

let restorePlatform: () => void;
beforeEach(() => {
  restorePlatform = mockPlatform("windows");
  localStorage.removeItem("fadogen-startup-played");
});

afterEach(async () => {
  restorePlatform();
  localStorage.removeItem("fadogen-startup-played");
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
});

/** A startup with no tray to translate and no update to offer. */
function mockStartupPlugins() {
  mockPlugins({
    "plugin:tray|get_by_id": () => null,
    "plugin:window|show": () => {},
    "plugin:updater|check": () => null,
  });
}

test("a route error offers a reload that invalidates the router and resets the boundary", async () => {
  mockCommands();
  const router = createRouter({ routeTree: createRootRoute(), history: createMemoryHistory() });
  const invalidate = spyOn(router, "invalidate").mockResolvedValue(undefined);
  let resets = 0;
  await renderWithProviders(
    <RouterContextProvider router={router}>
      <ErrorFallback
        error={new Error("offline")}
        reset={() => {
          resets++;
        }}
      />
    </RouterContextProvider>,
  );
  expect(screen.getByText("offline")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Reload" }));
  expect(invalidate).toHaveBeenCalledTimes(1);
  expect(resets).toBe(1);
});

test("a failed settings read shows the window and allows a reload", async () => {
  mockWindows("main");
  let shows = 0;
  mockCommands({
    getSettings: () => {
      throw new Error("unavailable");
    },
  });
  mockPlugins({ "plugin:window|show": () => void shows++ });
  const reload = spyOn(window.location, "reload").mockImplementation(() => {});
  try {
    await act(async () => {
      await renderWithProviders(<StoreInitializer>Home</StoreInitializer>);
    });
    fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
    expect(reload).toHaveBeenCalledTimes(1);
    expect(shows).toBeGreaterThan(0);
    expect(screen.queryByText("Home") === null).toBe(true);
  } finally {
    reload.mockRestore();
  }
});

test("startup checks certificate trust even if settings report completion", async () => {
  mockWindows("main");
  const previous = i18n.language;
  const initialize = spyOn(useThemeStore.getState(), "initialize").mockImplementation(() => {});
  const trust = Promise.withResolvers<PkiStatus>();
  const backend = mockCommands({
    getSettings: () => ({ ...SETTINGS, onboardingCompleted: false, language: "en" }),
    consumeInitialMinimize: () => false,
    getPkiStatus: () => trust.promise,
    setupPki: () => [],
  });
  mockStartupPlugins();
  try {
    await renderWithProviders(<StoreInitializer>Home</StoreInitializer>);
    await waitFor(() => expect(sent(backend.calls, "getPkiStatus")).toHaveLength(1));
    const intro = document.querySelector('[data-playing="true"]');
    expect(intro !== null).toBe(true);
    expect(screen.queryByText("Home") === null).toBe(true);
    await act(async () => trust.resolve({ status: "NeedsInstallation", certutil_command: null }));
    expect(screen.queryByRole("dialog") === null).toBe(true);
    expect(document.querySelector('[data-playing="true"]') === intro).toBe(true);
    const end = new Event("animationend", { bubbles: true });
    Object.defineProperty(end, "animationName", { value: "fd-turn" });
    fireEvent(intro!, end);
    const proceed = await screen.findByRole("button", { name: "Continue" });
    expect(screen.queryByText("Home") === null).toBe(true);
    fireEvent.click(proceed);
    await waitFor(() => expect(screen.queryByText("Home") !== null).toBe(true));
    expect(sent(backend.calls, "setupPki")).toHaveLength(1);
    expect(document.querySelector('[data-playing="true"]') === null).toBe(true);
  } finally {
    initialize.mockRestore();
    useUpdaterStore.getState().dismiss();
    await i18n.changeLanguage(previous);
  }
});

test("a completed profile starts with its saved settings and never replays the end of onboarding", async () => {
  mockWindows("main");
  const previous = i18n.language;
  const initialize = spyOn(useThemeStore.getState(), "initialize").mockImplementation(() => {});
  const backend = mockCommands({
    getSettings: () => ({ ...SETTINGS, theme: "dark", language: "fr" }),
    hasAgeKey: () => true,
    hasUserBlob: () => true,
    consumeInitialMinimize: () => false,
    getPkiStatus: () => ({ status: "Ready", refused_databases: [] }),
  });
  mockStartupPlugins();
  try {
    await renderWithProviders(<StoreInitializer>Home</StoreInitializer>);
    await waitFor(() => expect(screen.queryByText("Home") !== null).toBe(true));
    await waitFor(() => expect(sent(backend.calls, "getPkiStatus").length).toBeGreaterThan(0));
    // The backend starts the services of a completed profile by itself. A
    // second start would race its cleanup of the previous run's processes.
    expect(sent(backend.calls, "postOnboardingInit")).toHaveLength(0);
    expect(initialize.mock.calls).toEqual([["dark"]]);
    expect(i18n.language).toBe("fr");
    expect(localStorage.getItem("fadogen-startup-played")).toBeNull();
  } finally {
    initialize.mockRestore();
    useUpdaterStore.getState().dismiss();
    await i18n.changeLanguage(previous);
  }
});

test("a browser that refused the certificate is named without blocking the app", async () => {
  mockWindows("main");
  const previous = i18n.language;
  const initialize = spyOn(useThemeStore.getState(), "initialize").mockImplementation(() => {});
  mockCommands({
    getSettings: () => ({ ...SETTINGS, language: "en" }),
    hasAgeKey: () => true,
    hasUserBlob: () => true,
    consumeInitialMinimize: () => false,
    getPkiStatus: () => ({
      status: "Ready",
      refused_databases: ["/home/demo/.mozilla/firefox/abcd.default"],
    }),
  });
  mockStartupPlugins();
  try {
    await renderWithProviders(
      <>
        <StoreInitializer>Home</StoreInitializer>
        <Toaster />
      </>,
    );
    await screen.findByText("Firefox or Chrome could not get the local certificate");
    expect(screen.queryByText("/home/demo/.mozilla/firefox/abcd.default") !== null).toBe(true);
    expect(screen.queryByText("Home") !== null).toBe(true);
    expect(screen.queryByRole("dialog") === null).toBe(true);
  } finally {
    toast.dismiss();
    initialize.mockRestore();
    useUpdaterStore.getState().dismiss();
    await i18n.changeLanguage(previous);
  }
});

test("finishing onboarding starts the backend services once", async () => {
  localStorage.setItem("fadogen-startup-played", "1");
  mockWindows("main");
  const previous = i18n.language;
  const initialize = spyOn(useThemeStore.getState(), "initialize").mockImplementation(() => {});
  const backend = mockCommands({
    getSettings: () => ({ ...SETTINGS, onboardingCompleted: false, language: "en" }),
    hasAgeKey: () => true,
    hasUserBlob: () => true,
    consumeInitialMinimize: () => false,
    getPkiStatus: () => ({ status: "Ready", refused_databases: [] }),
    postOnboardingInit: () => null,
  });
  mockStartupPlugins();
  const starts = () => sent(backend.calls, "postOnboardingInit").length;
  try {
    const { client } = await renderWithProviders(<StoreInitializer>Home</StoreInitializer>);
    await waitFor(() => expect(screen.queryByText("Home") !== null).toBe(true));
    expect(starts()).toBe(0);
    act(() => {
      client.setQueryData(settingsKeys.all, { ...SETTINGS, language: "en" });
    });
    await waitFor(() => expect(starts()).toBe(1));
  } finally {
    initialize.mockRestore();
    useUpdaterStore.getState().dismiss();
    await i18n.changeLanguage(previous);
  }
});
