import { afterEach, expect, test } from "bun:test";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import type { Team } from "@/types";
import { ProjectProduction } from "@/components/projects/project-production";
import { ServerDetail } from "@/components/servers/server-detail";
import { siteQuery } from "@/lib/queries/deployment";
import { integrationKeys, profileKeys, projectKeys, serverKeys, teamKeys } from "@/lib/query-keys";
import { linked } from "@/test/production";
import { project } from "@/test/project";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { withRouter } from "@/test/router";
import { server } from "@/test/server";
import { team } from "@/test/team";

afterEach(() => {
  cleanup();
  document.getElementById("team-actions")?.remove();
  clearMocks();
});

const button = (name: string) => screen.getByRole("button", { name });
const errorMessage = "Team permissions unavailable. Changes are paused.";
const current: Team = { ...team, servers: [server] };

async function mount(view: "project" | "server") {
  const client = testQueryClient();
  let resolveTeam = async (): Promise<Team> => current;
  const { calls } = mockCommands({ resolveCurrentTeam: () => resolveTeam() });
  client.setQueryData(teamKeys.currentTeam(), current);
  client.setQueryData(serverKeys.list(), [server]);
  client.setQueryData(projectKeys.list(), [project]);
  client.setQueryData(profileKeys.githubConnected(), false);
  client.setQueryData(integrationKeys.providers(), []);
  client.setQueryData(siteQuery(team.id, server.id).queryKey, []);
  const toolbar = document.createElement("div");
  toolbar.id = "team-actions";
  document.body.append(toolbar);
  const page =
    view === "project" ? (
      <ProjectProduction project={project} actions={toolbar} />
    ) : (
      <ServerDetail id={server.id} />
    );
  const { container } = await renderWithProviders(withRouter(page), { client });
  return {
    container,
    writes: () => calls.filter(({ command }) => command !== "resolveCurrentTeam"),
    async refresh(next: () => Promise<Team>) {
      resolveTeam = next;
      await client.invalidateQueries({ queryKey: teamKeys.currentTeam() });
    },
    retry(next: Team) {
      resolveTeam = async () => next;
      fireEvent.click(button("Try again"));
    },
  };
}

async function unavailable(): Promise<Team> {
  throw new Error("offline");
}

test("a team read failure suspends the draft until the same admin recovers", async () => {
  const { container, writes, refresh, retry } = await mount("project");
  fireEvent.click(button("Link to a server"));
  const domain = screen.getByLabelText<HTMLInputElement>("Domain");
  const repository = screen.getByLabelText<HTMLInputElement>("GHCR repository");
  fireEvent.change(domain, { target: { value: "demo.example.com" } });
  repository.focus();
  fireEvent.change(repository, { target: { value: "ghcr.io/owner/demo" } });
  await refresh(unavailable);
  await screen.findByText(errorMessage);
  expect(repository.closest("form")!.closest("fieldset")!.disabled).toBe(true);
  fireEvent.submit(container.querySelector("form")!);
  expect(writes().length).toBe(0);
  retry(current);
  await waitFor(() => expect(screen.queryByText(errorMessage) === null).toBe(true));
  expect(screen.getByLabelText<HTMLInputElement>("Domain").value).toBe("demo.example.com");
  expect(screen.getByLabelText<HTMLInputElement>("GHCR repository").value).toBe(
    "ghcr.io/owner/demo",
  );
  expect(document.activeElement === repository).toBe(true);
  expect(writes().length).toBe(0);
});

test("a confirmed member role discards the previous admin draft", async () => {
  const { refresh, retry, writes } = await mount("project");
  fireEvent.click(button("Link to a server"));
  fireEvent.change(screen.getByLabelText("Domain"), { target: { value: "draft.example.com" } });
  await refresh(unavailable);
  await screen.findByText(errorMessage);
  retry({ ...current, role: "member", deploymentSites: [linked] });
  await screen.findByText(linked.configuration.repository);
  expect(screen.queryByLabelText("Domain") === null).toBe(true);
  expect(screen.queryAllByRole("button")).toHaveLength(0);
  await refresh(async () => current);
  fireEvent.click(await screen.findByRole("button", { name: "Link to a server" }));
  expect(screen.getByLabelText<HTMLInputElement>("Domain").value).toBe("");
  expect(writes().length).toBe(0);
});

test("an ordinary server refresh keeps actions until a failed team read closes the dialog", async () => {
  const { refresh, retry, writes } = await mount("server");
  fireEvent.click(button("Delete server"));
  await screen.findByRole("dialog");
  const read = Promise.withResolvers<Team>();
  const request = refresh(() => read.promise);
  screen.getByRole("dialog");
  read.reject(new Error("offline"));
  await request;
  await screen.findByText(errorMessage);
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  screen.getByText("Server details");
  expect(screen.queryByText("Prepare the production proxy") === null).toBe(true);
  expect(screen.queryByRole("button", { name: "Delete server" }) === null).toBe(true);
  retry(current);
  await screen.findByText("Prepare the production proxy");
  expect(screen.queryByRole("dialog") === null).toBe(true);
  button("Rename server");
  await refresh(unavailable);
  await screen.findByText(errorMessage);
  retry({ ...current, role: "member" });
  await waitFor(() => expect(screen.queryByText(errorMessage) === null).toBe(true));
  expect(screen.queryByRole("button", { name: "Rename server" }) === null).toBe(true);
  expect(screen.queryByText("Prepare the production proxy") === null).toBe(true);
  expect(writes().length).toBe(0);
});

test("switching teams after a failed read releases the suspended draft", async () => {
  const { refresh, retry, writes } = await mount("project");
  fireEvent.click(button("Link to a server"));
  fireEvent.change(screen.getByLabelText("Domain"), { target: { value: "private.example.com" } });
  await refresh(unavailable);
  await screen.findByText(errorMessage);
  retry({ ...current, id: "another-team" });
  fireEvent.click(await screen.findByRole("button", { name: "Link to a server" }));
  expect(screen.getByLabelText<HTMLInputElement>("Domain").value).toBe("");
  expect(writes().length).toBe(0);
});
