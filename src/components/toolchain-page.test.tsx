import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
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
  const { calls } = mockCommands({
    getCompiler: ({ language }) =>
      language === "rust"
        ? { source: "rustup", version: "1.100.1", path: "/tools/bin/rustc" }
        : null,
  });
  const client = testQueryClient();
  client.setQueryData(projectKeys.list(), [project, go]);
  const { rerender } = await renderWithProviders(page("rust"), { client });
  expect(screen.getByText("No Rust projects")).toBeTruthy();
  await screen.findByText("1.100.1");
  expect(screen.getByText("rustup")).toBeTruthy();
  expect(screen.getByText("/tools/bin/rustc")).toBeTruthy();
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
  await screen.findByText("No compiler detected");
  expect(screen.queryByText("1.100.1")).toBeNull();
  expect(calls).toEqual([
    { command: "getCompiler", args: { language: "rust" } },
    { command: "getCompiler", args: { language: "go" } },
  ]);
});

test("setup stays pending across navigation, recovers from failure and stays local to the row", async () => {
  const first = Promise.withResolvers<null>();
  let setups = 0;
  const { calls } = mockCommands({
    getCompiler: () =>
      setups === 2 ? { source: "fadogen", version: "1.27.5", path: "/tools/go/bin/go" } : null,
    prepareProjectGo: () => (++setups === 1 ? first.promise : null),
  });
  const client = testQueryClient();
  const other: Project = { ...go, name: "weather", id: "weather" };
  client.setQueryData(projectKeys.list(), [go, other]);
  const { rerender } = await renderWithProviders(page("go"), { client });
  fireEvent.click(screen.getAllByRole("button", { name: "Prepare Go" })[0]);
  await waitFor(() => expect(setups).toBe(1));
  rerender(page("rust"));
  rerender(page("go"));
  const pending = screen.getByRole("button", { name: "Preparing Go…" });
  expect(pending.getAttribute("aria-disabled")).toBe("true");
  fireEvent.click(pending);
  first.reject(new Error("download failed"));
  await screen.findByRole("alert");
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  await screen.findByText("Ready");
  await screen.findByText("1.27.5");
  expect(screen.getByText("Fadogen")).toBeTruthy();
  expect(screen.getAllByRole("button", { name: "Prepare Go" })).toHaveLength(1);
  expect(calls.filter(({ command }) => command !== "getCompiler")).toEqual([
    { command: "prepareProjectGo", args: { id: go.id } },
    { command: "prepareProjectGo", args: { id: go.id } },
  ]);
});

test("failure to read projects offers a retry instead of an empty page", async () => {
  let failed = false;
  const { calls } = mockCommands({
    getCompiler: () => null,
    listProjects: () => {
      if (!failed) {
        failed = true;
        throw new Error("read failed");
      }
      return [go];
    },
  });
  await renderWithProviders(page("go"));
  await screen.findByRole("alert");
  expect(screen.queryByText("No Go projects")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  await screen.findByRole("link", { name: /^news/ });
  expect([...new Set(calls.map(({ command }) => command))].sort()).toEqual([
    "getCompiler",
    "listProjects",
  ]);
});

test("refresh retries an inventory error without running setup or disrupting the project list", async () => {
  let reads = 0;
  const { calls } = mockCommands({
    getCompiler: () => {
      reads++;
      if (reads === 1) throw new Error("compiler lookup failed");
      if (reads === 2) return { source: "mise", version: null, path: "/mise/shims/go" };
      return { source: "system", version: "1.26.3", path: "/usr/bin/go" };
    },
  });
  const client = testQueryClient();
  client.setQueryData(projectKeys.list(), [go]);
  await renderWithProviders(page("go"), { client });
  await screen.findByRole("alert");
  expect(screen.getByRole("link", { name: /^news/ })).toBeTruthy();
  const refresh = screen.getByRole("button", { name: "Refresh" });
  fireEvent.click(refresh);
  await screen.findByText("Unknown version");
  expect(screen.getByText("mise")).toBeTruthy();
  expect(screen.getByText("/mise/shims/go")).toBeTruthy();
  expect(screen.queryByText("No compiler detected")).toBeNull();
  fireEvent.click(refresh);
  await screen.findByText("1.26.3");
  expect(screen.getByText("System")).toBeTruthy();
  expect(screen.getByText("/usr/bin/go")).toBeTruthy();
  expect(calls.map(({ command }) => command)).toEqual(Array(3).fill("getCompiler"));
});

test.each(["rust", "go"] as const)(
  "%s links retain long project identifiers alongside setup",
  async (language) => {
    mockCommands({ getCompiler: () => null });
    const local = {
      ...(language === "rust" ? rust : go),
      name: "workshop-" + "project".repeat(12),
      path: "/work/" + "folder".repeat(24),
    };
    const client = testQueryClient();
    client.setQueryData(projectKeys.list(), [local]);
    await renderWithProviders(page(language), { client });
    const link = screen.getByRole("link", { name: local.name + " " + local.path });
    const setup = screen.getByRole("button", {
      name: language === "rust" ? "Prepare Rust" : "Prepare Go",
    });
    expect(link.contains(screen.getByTitle(local.path))).toBe(true);
    expect(setup.getAttribute("aria-describedby")).toBe(screen.getByTitle(local.name).id);
  },
);
