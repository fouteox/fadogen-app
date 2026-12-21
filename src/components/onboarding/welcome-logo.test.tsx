import { afterEach, beforeEach, describe, expect, spyOn, test } from "bun:test";
import type { Window as HappyWindow } from "happy-dom";
import { StrictMode } from "react";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import logo from "@/assets/logo.svg?no-inline";
import welcome from "@/assets/welcome.svg?no-inline";
import { mockCommands } from "@/bindings";
import { SETTINGS } from "@/test/settings";
import { settingsKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import type { Settings } from "@/types";
import { OnboardingModal } from "./onboarding-modal";

const settings = { ...SETTINGS, onboardingCompleted: false };

const seen = "fadogen-welcome-seen";
const image = () => document.querySelector<HTMLImageElement>('[role="dialog"] img');
const source = () => image()?.getAttribute("src");

// Happy DOM needs a base URL to resolve imported image paths.
const browser = (window as unknown as HappyWindow).happyDOM;
const initialURL = document.location.href;
beforeEach(() => {
  browser.setURL("https://tauri.localhost/");
  localStorage.removeItem(seen);
});

afterEach(() => {
  cleanup();
  browser.setURL(initialURL);
  clearMocks();
  localStorage.removeItem(seen);
});

async function welcomeScreen(language = "en") {
  const client = testQueryClient();
  client.setQueryData(settingsKeys.all, settings);
  mockCommands({ generateAgeKey: () => new Promise<never>(() => {}) });
  return renderWithProviders(
    <StrictMode>
      <OnboardingModal />
    </StrictMode>,
    { client, language },
  );
}

describe("first launch", () => {
  test("never opens the welcome screen for placeholder settings or an existing profile", async () => {
    const pending = Promise.withResolvers<Settings>();
    mockCommands({ getSettings: () => pending.promise });
    const { client } = await renderWithProviders(<OnboardingModal />);
    expect(screen.queryByRole("dialog") === null).toBe(true);
    pending.resolve(SETTINGS);
    await waitFor(() => expect(client.isFetching()).toBe(0));
    expect(screen.queryByRole("dialog") === null).toBe(true);
    expect(localStorage.getItem(seen)).toBeNull();
  });

  test("plays once, leaves both choices usable and stays still on Back and relaunch", async () => {
    await welcomeScreen();
    expect(source()).toBe(welcome);
    expect(image()?.alt).toBe("");
    expect(screen.queryByRole("img") === null).toBe(true);
    const existing = screen.getByRole("button", { name: "Yes, I have a key" });
    const create = screen.getByRole("button", { name: "No, I'm new" });
    expect(existing.hasAttribute("disabled")).toBe(false);
    expect(create.hasAttribute("disabled")).toBe(false);
    fireEvent.click(existing);
    expect(image() === null).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(source()).toBe(logo);
    cleanup();
    await welcomeScreen("fr");
    expect(screen.getByText("Bienvenue dans Fadogen !")).toBeTruthy();
    expect(source()).toBe(logo);
  });

  test("can start key generation before the animation finishes", async () => {
    await welcomeScreen();
    fireEvent.click(screen.getByRole("button", { name: "No, I'm new" }));
    expect(image() === null).toBe(true);
    expect(screen.getByText("Generating your key")).toBeTruthy();
  });

  test("uses the static logo when reduced motion is requested", async () => {
    const device = browser.settings.device;
    const original = device.prefersReducedMotion;
    device.prefersReducedMotion = "reduce";
    try {
      await welcomeScreen();
      expect(source()).toBe(logo);
    } finally {
      device.prefersReducedMotion = original;
    }
  });

  test("stops when the motion preference changes and never restarts in place", async () => {
    const match = window.matchMedia.bind(window);
    const media = match("(prefers-reduced-motion: reduce)");
    const query = spyOn(window, "matchMedia").mockImplementation((value) =>
      value === media.media ? media : match(value),
    );
    try {
      await welcomeScreen();
      expect(source()).toBe(welcome);
      for (const matches of [true, false]) {
        act(() => {
          media.dispatchEvent(new MediaQueryListEvent("change", { matches }));
        });
        expect(source()).toBe(logo);
      }
    } finally {
      query.mockRestore();
    }
  });

  test("keeps onboarding usable if storage cannot record the first visit", async () => {
    const original = localStorage.setItem;
    Object.defineProperty(localStorage, "setItem", {
      configurable: true,
      value: () => {
        throw new DOMException("Full", "QuotaExceededError");
      },
    });
    try {
      await welcomeScreen();
      expect(source()).toBe(logo);
      expect(screen.getAllByRole("button")).toHaveLength(2);
    } finally {
      Object.defineProperty(localStorage, "setItem", { value: original });
    }
  });

  test("waits for a hidden window to become visible and handles a missing animation", async () => {
    Object.defineProperty(document, "hidden", { configurable: true, value: true });
    try {
      await welcomeScreen();
      expect(source()).toBeUndefined();
      expect(localStorage.getItem(seen)).toBeNull();
    } finally {
      Reflect.deleteProperty(document, "hidden");
    }
    fireEvent(document, new Event("visibilitychange"));
    await waitFor(() => expect(source()).toBe(welcome));
    fireEvent.error(image()!);
    expect(source()).toBe(logo);
  });
});
