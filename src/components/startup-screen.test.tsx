import { afterEach, beforeEach, expect, mock, spyOn, test } from "bun:test";
import type { Window as HappyWindow } from "happy-dom";
import { StrictMode } from "react";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { renderWithProviders } from "@/test/render";
import { StartupScreen } from "./startup-screen";

const seen = "fadogen-startup-played";
const playing = () => document.querySelector('[data-playing="true"]') !== null;

beforeEach(() => {
  mockCommands();
  localStorage.removeItem(seen);
  localStorage.removeItem("fadogen-welcome-seen");
});

afterEach(() => {
  cleanup();
  clearMocks();
  localStorage.removeItem(seen);
  localStorage.removeItem("fadogen-welcome-seen");
});

async function launch(preview = false) {
  const finish = mock(() => {});
  await renderWithProviders(
    <StrictMode>
      <StartupScreen onFinish={finish} preview={preview} />
    </StrictMode>,
  );
  return finish;
}

function endAnimation(name: string) {
  const event = new Event("animationend", { bubbles: true });
  Object.defineProperty(event, "animationName", { value: name });
  fireEvent(document.querySelector('[data-playing="true"]')!, event);
}

test("a previous welcome dialog and an interrupted launch do not count as playback", async () => {
  localStorage.setItem("fadogen-welcome-seen", "1");
  await launch();
  expect(playing()).toBe(true);
  endAnimation("fd-hop");
  cleanup();
  expect(localStorage.getItem(seen)).toBeNull();
  await launch();
  expect(playing()).toBe(true);
});

test("only the final turn releases setup and the intro never replays on relaunch", async () => {
  const finish = await launch();
  expect(screen.getByRole("status").textContent?.includes("Loading...")).toBe(false);
  expect(playing()).toBe(true);
  for (const name of ["fd-hop", "fd-slide", "fd-away", "fd-turn"]) {
    expect(finish).not.toHaveBeenCalled();
    expect(localStorage.getItem(seen)).toBeNull();
    endAnimation(name);
  }
  expect(finish).toHaveBeenCalledTimes(1);
  expect(localStorage.getItem(seen)).toBe("1");
  expect(playing()).toBe(false);
  cleanup();
  const next = await launch();
  expect(next).toHaveBeenCalled();
  expect(playing()).toBe(false);
});

test("a local preview does not consume a first launch or depend on a previous one", async () => {
  await launch(true);
  endAnimation("fd-turn");
  expect(localStorage.getItem(seen)).toBeNull();
  cleanup();
  localStorage.setItem(seen, "1");
  await launch(true);
  expect(playing()).toBe(true);
});

test("a hidden window does not consume the first launch", async () => {
  Object.defineProperty(document, "hidden", { configurable: true, value: true });
  try {
    const finish = await launch();
    expect(playing()).toBe(false);
    expect(finish).not.toHaveBeenCalled();
    expect(localStorage.getItem(seen)).toBeNull();
  } finally {
    Reflect.deleteProperty(document, "hidden");
  }
  fireEvent(document, new Event("visibilitychange"));
  await waitFor(() => expect(playing()).toBe(true));
  expect(localStorage.getItem(seen)).toBeNull();
});

test("reduced motion goes straight to setup", async () => {
  const device = (window as unknown as HappyWindow).happyDOM.settings.device;
  const original = device.prefersReducedMotion;
  device.prefersReducedMotion = "reduce";
  try {
    const finish = await launch();
    expect(finish).toHaveBeenCalled();
    expect(playing()).toBe(false);
    expect(localStorage.getItem(seen)).toBeNull();
  } finally {
    device.prefersReducedMotion = original;
  }
});

test("enabling reduced motion during the intro ends it immediately", async () => {
  const match = window.matchMedia.bind(window);
  const media = match("(prefers-reduced-motion: reduce)");
  const query = spyOn(window, "matchMedia").mockImplementation((value) =>
    value === media.media ? media : match(value),
  );
  try {
    const finish = await launch();
    expect(playing()).toBe(true);
    act(() => media.dispatchEvent(new MediaQueryListEvent("change", { matches: true })));
    expect(finish).toHaveBeenCalled();
    expect(playing()).toBe(false);
    expect(localStorage.getItem(seen)).toBeNull();
  } finally {
    query.mockRestore();
  }
});

test("storage failure never blocks setup", async () => {
  const original = localStorage.setItem;
  Object.defineProperty(localStorage, "setItem", {
    configurable: true,
    value: () => {
      throw new DOMException("Full", "QuotaExceededError");
    },
  });
  try {
    const finish = await launch();
    endAnimation("fd-turn");
    expect(finish).toHaveBeenCalled();
    expect(playing()).toBe(false);
  } finally {
    Object.defineProperty(localStorage, "setItem", { configurable: true, value: original });
  }
});
