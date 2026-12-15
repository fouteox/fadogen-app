import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { renderWithProviders } from "@/test/render";
import { ProjectLaravelCli } from "./project-laravel-cli";

afterEach(() => clearMocks());

test("a failed release check can be retried on the same project", async () => {
  const calls: unknown[] = [];
  mockIPC((cmd, args) => {
    calls.push([cmd, args]);
    if (calls.length === 1) throw new Error("Offline");
    return null;
  });
  await renderWithProviders(<ProjectLaravelCli id="shop" />, { language: "en" });
  const button = screen.getByRole("button", { name: "Set up Laravel CLI" });
  fireEvent.click(button);
  expect(await screen.findByText(/Offline/)).toBeTruthy();
  fireEvent.click(button);
  expect(await screen.findByText("Ready")).toBeTruthy();
  expect(calls).toEqual([
    ["prepare_laravel_cli", { id: "shop" }],
    ["prepare_laravel_cli", { id: "shop" }],
  ]);
});
