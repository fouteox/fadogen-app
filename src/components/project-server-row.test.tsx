import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { projectKeys } from "@/lib/query-keys";
import { projectFixture } from "@/test/project";
import type { Project } from "@/types";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { ProjectServerRow } from "./project-server-row";

afterEach(() => clearMocks());

test("detecting again refreshes the project detail and list", async () => {
  const project: Project = { ...projectFixture(), server: "laravel-go" };
  const updated: Project = { ...project, server: "laravel-rust" };
  const client = testQueryClient();
  client.setQueryData(projectKeys.list(), [project]);
  client.setQueryData(projectKeys.detail(project.id), project);
  mockIPC((cmd, args) => {
    expect(cmd).toBe("detect_project_server");
    expect(args).toEqual({ id: project.id });
    return updated;
  });
  await renderWithProviders(<ProjectServerRow project={project} />, { client, language: "en" });
  expect(screen.getByText("Laravel Go")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Detect again" }));
  await waitFor(() => {
    expect(client.getQueryData(projectKeys.detail(project.id))).toEqual(updated);
    expect(client.getQueryData(projectKeys.list())).toEqual([updated]);
  });
});
