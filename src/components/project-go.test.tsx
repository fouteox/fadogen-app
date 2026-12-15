import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { renderWithProviders } from "@/test/render";
import { ProjectGo } from "./project-go";

afterEach(() => clearMocks());

test("Go setup runs on request and reports completion for the selected project", async () => {
  const calls: unknown[] = [];
  mockIPC((cmd, args) => {
    calls.push([cmd, args]);
    return null;
  });
  await renderWithProviders(<ProjectGo id="shop" />, { language: "en" });
  expect(calls).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: "Set up Go" }));
  expect(await screen.findByText("Ready")).toBeTruthy();
  expect(calls).toEqual([["prepare_project_go", { id: "shop" }]]);
});
