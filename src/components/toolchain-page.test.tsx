import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { projectKeys } from "@/lib/query-keys";
import type { Language } from "@/lib/toolchains";
import { project } from "@/test/project";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { withRouter } from "@/test/router";
import type { Project } from "@/types";
import { ToolchainPage } from "./toolchain-page";

afterEach(() => clearMocks());

const rust: Project = { ...project, name: "shop", id: "shop", server: "laravel-rust" };
const go: Project = { ...project, name: "news", id: "news", server: "laravel-go" };
const page = (language: Language) => withRouter(<ToolchainPage language={language} />);

test("language screens follow the project cache, link to development and never install on entry", async () => {
  const calls: string[] = [];
  mockIPC((cmd) => calls.push(cmd));
  const client = testQueryClient();
  client.setQueryData(projectKeys.list(), [project, go]);
  const { rerender } = await renderWithProviders(page("rust"), { client });
  expect(screen.getByText("No Rust projects")).toBeTruthy();
  expect(screen.getByRole("link", { name: "View projects" }).getAttribute("href")).toBe(
    "/projects",
  );
  client.setQueryData(projectKeys.list(), [rust, project, go]);
  const shop = await screen.findByRole("link", { name: /^shop/ });
  expect(shop.getAttribute("href")).toBe("/projects/shop?space=development");
  expect(screen.getAllByRole("listitem")).toHaveLength(1);
  rerender(page("go"));
  expect(screen.getByText("go.mod")).toBeTruthy();
  expect(screen.getByRole("link", { name: /^news/ })).toBeTruthy();
  expect(screen.getAllByRole("listitem")).toHaveLength(1);
  client.setQueryData(projectKeys.list(), []);
  await screen.findByText("No Go projects");
  expect(calls).toEqual([]);
});

test("setup stays pending across navigation, recovers from failure and stays local to the row", async () => {
  const calls: string[] = [];
  let fail = () => {};
  mockIPC((cmd) => {
    calls.push(cmd);
    if (calls.length === 1)
      return new Promise((_resolve, reject) => {
        fail = () => reject(new Error("download failed"));
      });
    return null;
  });
  const client = testQueryClient();
  const other: Project = { ...go, name: "weather", id: "weather" };
  client.setQueryData(projectKeys.list(), [go, other]);
  const { rerender } = await renderWithProviders(page("go"), { client });
  fireEvent.click(screen.getAllByRole("button", { name: "Prepare Go" })[0]);
  await waitFor(() => expect(calls.length).toBe(1));
  rerender(page("rust"));
  rerender(page("go"));
  const pending = screen.getByRole("button", { name: "Preparing Go…" });
  expect(pending.getAttribute("aria-disabled")).toBe("true");
  fireEvent.click(pending);
  fail();
  await screen.findByRole("alert");
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  await screen.findByText("Ready");
  expect(screen.getAllByRole("button", { name: "Prepare Go" })).toHaveLength(1);
  expect(calls).toEqual(["prepare_project_go", "prepare_project_go"]);
});

test("failure to read projects offers a retry instead of an empty page", async () => {
  let failed = false;
  mockIPC((cmd) => {
    expect(cmd).toBe("list_projects");
    if (!failed) {
      failed = true;
      throw new Error("read failed");
    }
    return [go];
  });
  await renderWithProviders(page("go"));
  await screen.findByRole("alert");
  expect(screen.queryByText("No Go projects")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  await screen.findByRole("link", { name: /^news/ });
});
