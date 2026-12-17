import { afterEach, expect, spyOn, test } from "bun:test";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import {
  createRootRoute,
  createRouter,
  createMemoryHistory,
  RouterContextProvider,
} from "@tanstack/react-router";
import i18n from "@/i18n";
import { useUpdaterStore } from "@/stores/updater";
import { useThemeStore } from "@/stores/theme";
import { renderWithProviders } from "@/test/render";
import { SETTINGS } from "@/test/settings";
import { settingsKeys } from "@/lib/query-keys";
import { ErrorFallback } from "./error-fallback";
import { StoreInitializer } from "./store-initializer";

afterEach(async () => {
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
});

test("a route error offers a reload that invalidates the router and resets the boundary", async () => {
  mockIPC(() => null);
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
  const calls: string[] = [];
  mockIPC(
    (cmd) => {
      calls.push(cmd);
      if (cmd === "get_settings") throw new Error("unavailable");
      return null;
    },
    { shouldMockEvents: true },
  );
  const reload = spyOn(window.location, "reload").mockImplementation(() => {});
  try {
    await act(async () => {
      await renderWithProviders(<StoreInitializer>Home</StoreInitializer>);
    });
    fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
    expect(reload).toHaveBeenCalledTimes(1);
    expect(calls.includes("plugin:window|show")).toBe(true);
    expect(screen.queryByText("Home") === null).toBe(true);
  } finally {
    reload.mockRestore();
  }
});

test("startup checks certificate trust even if settings report completion", async () => {
  mockWindows("main");
  const previous = i18n.language;
  const initialize = spyOn(useThemeStore.getState(), "initialize").mockImplementation(() => {});
  const requests: string[] = [];
  mockIPC(
    (cmd) => {
      requests.push(cmd);
      if (cmd === "get_settings")
        return { ...SETTINGS, onboardingCompleted: false, language: "en" };
      if (cmd === "consume_initial_minimize") return false;
      if (cmd === "get_pki_status") return { status: "NeedsInstallation" };
      return null;
    },
    { shouldMockEvents: true },
  );
  try {
    await renderWithProviders(<StoreInitializer>Home</StoreInitializer>);
    const proceed = await screen.findByRole("button", { name: "Continue" });
    expect(screen.queryByText("Home") === null).toBe(true);
    fireEvent.click(proceed);
    await waitFor(() => expect(screen.queryByText("Home") !== null).toBe(true));
    expect(requests.filter((cmd) => cmd === "setup_pki")).toHaveLength(1);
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
  const requests: string[] = [];
  mockIPC(
    (cmd) => {
      requests.push(cmd);
      if (cmd === "get_settings") return { ...SETTINGS, theme: "dark", language: "fr" };
      if (cmd === "has_age_key" || cmd === "has_user_blob") return true;
      if (cmd === "consume_initial_minimize") return false;
      if (cmd === "get_pki_status") return { status: "Ready" };
      return null;
    },
    { shouldMockEvents: true },
  );
  try {
    await renderWithProviders(<StoreInitializer>Home</StoreInitializer>);
    await waitFor(() => expect(screen.queryByText("Home") !== null).toBe(true));
    await waitFor(() => expect(requests.includes("get_pki_status")).toBe(true));
    // The backend starts the services of a completed profile by itself. A
    // second start would race its cleanup of the previous run's processes.
    expect(requests.filter((cmd) => cmd === "post_onboarding_init")).toHaveLength(0);
    expect(initialize.mock.calls).toEqual([["dark"]]);
    expect(i18n.language).toBe("fr");
  } finally {
    initialize.mockRestore();
    useUpdaterStore.getState().dismiss();
    await i18n.changeLanguage(previous);
  }
});

test("finishing onboarding starts the backend services once", async () => {
  mockWindows("main");
  const previous = i18n.language;
  const initialize = spyOn(useThemeStore.getState(), "initialize").mockImplementation(() => {});
  const requests: string[] = [];
  mockIPC(
    (cmd) => {
      requests.push(cmd);
      if (cmd === "get_settings")
        return { ...SETTINGS, onboardingCompleted: false, language: "en" };
      if (cmd === "has_age_key" || cmd === "has_user_blob") return true;
      if (cmd === "consume_initial_minimize") return false;
      if (cmd === "get_pki_status") return { status: "Ready" };
      return null;
    },
    { shouldMockEvents: true },
  );
  const starts = () => requests.filter((cmd) => cmd === "post_onboarding_init").length;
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
