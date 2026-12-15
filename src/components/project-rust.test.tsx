import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { RustStatus } from "@/bindings";
import { renderWithProviders } from "@/test/render";
import { ProjectRust } from "./project-rust";

afterEach(() => clearMocks());

test("an older compiler offers an explicit update before retrying", async () => {
  const calls: unknown[] = [];
  mockIPC((cmd, args): RustStatus => {
    expect(cmd).toBe("prepare_project_rust");
    calls.push(args);
    return calls.length === 1
      ? { status: "updateAvailable", minimum: "1.101" }
      : { status: "ready" };
  });
  await renderWithProviders(<ProjectRust id="shop" />, { language: "en" });
  expect(calls).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: "Set up Rust" }));
  expect(await screen.findByText(/1\.101/)).toBeTruthy();
  expect(calls).toEqual([{ id: "shop", action: "prepare" }]);
  fireEvent.click(screen.getByRole("button", { name: "Update Rust" }));
  expect(await screen.findByText("Ready")).toBeTruthy();
  expect(calls[1]).toEqual({ id: "shop", action: "update" });
});

test("macOS offers the system developer tools installer", async () => {
  const calls: unknown[] = [];
  mockIPC((_cmd, args): RustStatus => {
    calls.push(args);
    return calls.length === 1 ? { status: "missingXcodeTools" } : { status: "ready" };
  });
  await renderWithProviders(<ProjectRust id="shop" />, { language: "en" });
  fireEvent.click(screen.getByRole("button", { name: "Set up Rust" }));
  fireEvent.click(await screen.findByRole("button", { name: "Install Command Line Tools" }));
  expect(await screen.findByText("Ready")).toBeTruthy();
  expect(calls[1]).toEqual({ id: "shop", action: "installDeveloperTools" });
});

test("a pinned compiler requires a selection change instead of a repeated update", async () => {
  mockIPC((): RustStatus => ({ status: "selectionRequired", minimum: "1.99" }));
  await renderWithProviders(<ProjectRust id="shop" />, { language: "en" });
  fireEvent.click(screen.getByRole("button", { name: "Set up Rust" }));
  expect(await screen.findByText(/Select Rust 1\.99 or later/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Update Rust" })).toBeNull();
});
