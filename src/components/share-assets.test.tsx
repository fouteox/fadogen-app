import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { renderWithProviders } from "@/test/render";
import { ShareAssets } from "./share-assets";

afterEach(() => clearMocks());

test("loopback assets trigger a warning and a build requires a deliberate click", async () => {
  const calls: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "local_vite_assets") return true;
    calls.push([cmd, args]);
    return "https://public.example";
  });
  await renderWithProviders(<ShareAssets id="shop" canStart />, { language: "en" });
  expect(await screen.findByText(/Visitors cannot reach/)).toBeTruthy();
  expect(calls).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: "Build assets and share" }));
  await waitFor(() =>
    expect(calls).toEqual([["start_quick_tunnel", { projectId: "shop", build: true }]]),
  );
});
