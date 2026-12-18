import { afterEach, expect, test } from "bun:test";
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { deployed, linked, workflowFixture } from "@/test/production";
import { project } from "@/test/project";
import { team } from "@/test/team";
import { server } from "@/test/server";
import { teamKeys } from "@/lib/query-keys";
import { siteQuery } from "@/lib/queries/deployment";
import type { WorkflowAction, ProductionWorkflow } from "@/lib/production-workflow";
import { ProjectProduction } from "./project-production";

afterEach(() => {
  cleanup();
  document.getElementById("workflow-toolbar")?.remove();
  clearMocks();
});

async function mount(workflow: ProductionWorkflow) {
  const calls: WorkflowAction[] = [];
  const commands: string[] = [];
  mockIPC((command) => {
    commands.push(command);
    return null;
  });
  const client = testQueryClient();
  client.setQueryData(teamKeys.currentTeam(), {
    ...team,
    servers: [server],
    deploymentSites: [linked],
  });
  client.setQueryData(siteQuery(team.id, server.id).queryKey, [deployed]);
  const actions = document.createElement("div");
  actions.id = "workflow-toolbar";
  document.body.append(actions);
  await renderWithProviders(
    <ProjectProduction
      project={project}
      actions={actions}
      workflow={{
        ...workflow,
        dispatch: async (action) => {
          calls.push(action);
          await workflow.dispatch(action);
        },
      }}
    />,
    { client },
  );
  return { calls, commands };
}

const button = (name: string) => screen.getByRole("button", { name });

test("cancel targets the current build and never invokes an SSH deployment", async () => {
  const { calls, commands } = await mount(workflowFixture());
  screen.getByText("Deployment in progress");
  screen.getByText("Build and publish");
  expect(button("Deploy").hasAttribute("disabled")).toBe(true);
  fireEvent.click(button("Cancel"));
  await waitFor(() => expect(calls).toEqual([{ kind: "cancel", runId: 3 }]));
  expect(commands).toHaveLength(0);
});

test("during rollout the current image remains visible and cancellation is explained", async () => {
  await mount({ ...workflowFixture(), canCancel: false });
  screen.getByText("Cancellation is unavailable during rollout.");
  screen.getByTitle(deployed.image);
  expect(screen.queryByRole("button", { name: "Cancel" }) === null).toBe(true);
});

test("a failed workflow offers a precise retry", async () => {
  const { calls } = await mount(workflowFixture("failed"));
  screen.getByText("Deployment failed");
  screen.getByText("Build and publish");
  screen.getByText("Still serving");
  screen.getByText("Current version");
  screen.getByText("Duration");
  within(screen.getByText("Build and publish").closest("section")!).getByRole("button", {
    name: "Open run on GitHub",
  });
  fireEvent.click(button("Re-run"));
  await waitFor(() => expect(calls).toEqual([{ kind: "retry", runId: 3 }]));
});

test("deploy and trigger selection dispatch separate commands", async () => {
  const { calls } = await mount(workflowFixture("succeeded"));
  fireEvent.change(screen.getByLabelText("Deployment trigger"), { target: { value: "manual" } });
  await waitFor(() => expect(calls).toEqual([{ kind: "configure", automatic: false }]));
  await waitFor(() => expect(button("Deploy").hasAttribute("disabled")).toBe(false));
  fireEvent.click(button("Deploy"));
  await waitFor(() => expect(calls[1]).toEqual({ kind: "deploy" }));
});

test("restore excludes the active digest and discloses the next push before dispatch", async () => {
  const { calls, commands } = await mount(workflowFixture("succeeded"));
  fireEvent.click(button("Restore this version"));
  const dialog = within(await screen.findByRole("dialog"));
  dialog.getByText(/aaaaaaa.*app\.example\.com.*srv.*next push/);
  expect(calls).toHaveLength(0);
  fireEvent.click(dialog.getByRole("button", { name: "Restore this version" }));
  await waitFor(() =>
    expect(calls).toEqual([{ kind: "restore", digest: "sha256:" + "a".repeat(64) }]),
  );
  expect(commands).toHaveLength(0);
});

test("a workflow from another site never replaces this site's controls", async () => {
  await mount({ ...workflowFixture(), siteId: "other" });
  button("Generate workflow");
  expect(screen.queryByRole("button", { name: "Deploy" }) === null).toBe(true);
});

test.each([
  [{ kind: "dns", expected: "192.0.2.1" }, "Check again", "check", "192.0.2.1"],
  [{ kind: "permission" }, "Check again", "check", "fine-grained"],
  [{ kind: "repository" }, "Check again", "check", "GitHub repository"],
  [{ kind: "workflow" }, "Create workflow file", "prepare", "commit and push"],
  [{ kind: "secrets" }, "Resume setup", "resume", "Linking stopped"],
] as const)(
  "a setup issue %p prevents deployment and offers a targeted remedy",
  async (issue, action, kind, message) => {
    const { calls, commands } = await mount({ ...workflowFixture("succeeded"), issue });
    expect(screen.getByText(new RegExp(message))).toBeTruthy();
    expect(button("Deploy").hasAttribute("disabled")).toBe(true);
    expect(button("Restore this version").hasAttribute("disabled")).toBe(true);
    fireEvent.click(button(action));
    await waitFor(() => expect(calls).toEqual([{ kind }]));
    expect(commands).toHaveLength(0);
  },
);

test("an older ongoing run blocks changes and keeps the remaining history readable", async () => {
  const workflow = workflowFixture();
  const [active, completed, other] = workflow.runs;
  await mount({ ...workflow, runs: [completed, active, other] });
  expect(button("Unlink site").hasAttribute("disabled")).toBe(true);
  expect(button("Restore this version").hasAttribute("disabled")).toBe(true);
  expect(button("Deploy").hasAttribute("disabled")).toBe(true);
  expect(screen.getByLabelText("Deployment trigger").hasAttribute("disabled")).toBe(true);
  screen.getByText("Current version");
  screen.getByText("Deployment in progress");
});

test("unlink stays disabled during a pending dispatch even before a run is observed", async () => {
  const pending = Promise.withResolvers<void>();
  const { calls } = await mount({
    ...workflowFixture("succeeded"),
    dispatch: () => pending.promise,
  });
  fireEvent.click(button("Deploy"));
  fireEvent.click(button("Deploy"));
  await waitFor(() => expect(button("Unlink site").hasAttribute("disabled")).toBe(true));
  expect(calls.length).toBe(1);
  pending.resolve();
  await waitFor(() => expect(button("Unlink site").hasAttribute("disabled")).toBe(false));
});

test("an unknown active image never offers a restore", async () => {
  await mount({ ...workflowFixture("succeeded"), activeDigest: undefined });
  expect(screen.queryAllByRole("button", { name: "Restore this version" }).length).toBe(0);
  screen.getByText("Duration");
});
