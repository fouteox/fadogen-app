import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { renderWithProviders } from "@/test/render";
import { ProjectProxyNotice } from "./project-proxy-notice";

afterEach(() => clearMocks());

test("a proxy notice names the file and goes away after the developer adds the line", async () => {
  const hint = { path: "bootstrap/app.go", line: 'm.Proxies = []string{"127.0.0.1", "::1"}' };
  let configured = false;
  const backend = mockCommands({ projectProxyNotice: () => (configured ? null : hint) });
  await renderWithProviders(<ProjectProxyNotice id="shop" />, { language: "en" });
  expect(await screen.findByText(hint.line)).toBeTruthy();
  expect(screen.getByText(/bootstrap\/app.go/)).toBeTruthy();
  configured = true;
  fireEvent.click(screen.getByRole("button", { name: "Check again" }));
  await waitFor(() => expect(screen.queryByText(hint.line) === null).toBe(true));
  const read = { command: "projectProxyNotice", args: { id: "shop" } };
  expect(backend.calls).toEqual([read, read]);
});
