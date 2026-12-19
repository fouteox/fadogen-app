import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { project } from "@/test/project";
import { withRouter } from "@/test/router";
import { renderWithProviders } from "@/test/render";
import { ProjectRust } from "./project-rust";

afterEach(() => clearMocks());

test("an older compiler offers an explicit update before retrying", async () => {
  const { calls } = mockCommands({
    prepareProjectRust: ({ action }) =>
      action === "prepare" ? { status: "updateAvailable", minimum: "1.101" } : { status: "ready" },
  });
  await renderWithProviders(
    withRouter(<ProjectRust project={{ ...project, id: "shop", server: "laravel-rust" }} />),
    { language: "en" },
  );
  expect(calls).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: "Prepare Rust" }));
  expect(await screen.findByText(/1\.101/)).toBeTruthy();
  expect(calls).toEqual([
    { command: "prepareProjectRust", args: { id: "shop", action: "prepare" } },
  ]);
  fireEvent.click(screen.getByRole("button", { name: "Update Rust" }));
  expect(await screen.findByText("Ready")).toBeTruthy();
  expect(document.activeElement === screen.getByRole("button", { name: "Prepare again" })).toBe(
    true,
  );
  expect(calls[1]).toEqual({
    command: "prepareProjectRust",
    args: { id: "shop", action: "update" },
  });
});

test.each([
  ["missingCc", "C compiler"],
  ["missingMsvc", "Visual Studio Build Tools"],
] as const)("the %s blocker stays with its project", async (status, message) => {
  mockCommands({ prepareProjectRust: () => ({ status }) });
  await renderWithProviders(
    withRouter(<ProjectRust project={{ ...project, server: "laravel-rust" }} />),
  );
  fireEvent.click(screen.getByRole("button", { name: "Prepare Rust" }));
  expect((await screen.findByRole("alert")).textContent).toContain(message);
  expect(screen.queryByText("Ready")).toBeNull();
});

test("macOS offers the system developer tools installer", async () => {
  const { calls } = mockCommands({
    prepareProjectRust: ({ action }) =>
      action === "prepare" ? { status: "missingXcodeTools" } : { status: "ready" },
  });
  await renderWithProviders(
    withRouter(<ProjectRust project={{ ...project, id: "shop", server: "laravel-rust" }} />),
    { language: "en" },
  );
  fireEvent.click(screen.getByRole("button", { name: "Prepare Rust" }));
  fireEvent.click(await screen.findByRole("button", { name: "Install Command Line Tools" }));
  expect(await screen.findByText("Ready")).toBeTruthy();
  expect(calls[1]).toEqual({
    command: "prepareProjectRust",
    args: { id: "shop", action: "installDeveloperTools" },
  });
});

test("a pinned compiler requires a selection change instead of a repeated update", async () => {
  mockCommands({
    prepareProjectRust: () => ({ status: "selectionRequired", minimum: "1.99" }),
  });
  await renderWithProviders(
    withRouter(<ProjectRust project={{ ...project, id: "shop", server: "laravel-rust" }} />),
    { language: "en" },
  );
  fireEvent.click(screen.getByRole("button", { name: "Prepare Rust" }));
  expect(await screen.findByText(/Select Rust 1\.99 or later/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Update Rust" })).toBeNull();
});
