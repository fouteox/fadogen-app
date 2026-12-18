import { expect, test } from "bun:test";
import type { ProcessView, Project } from "@/bindings";
import { buildFixture, projectFixture } from "@/test/project";
import { fullProject, IDENTITY } from "@/test/units";
import { nativeControls, podJournal, projectIndicator } from "./project-controls";
import { projectProcesses } from "./project-workspace";

const project: Project = { ...projectFixture(), server: "laravel-rust" };
const view = (rows: ProcessView[], p = project) => ({
  project: p,
  processes: projectProcesses(p, rows, []),
  available: true,
});

test("unknown and preparing processes do not expose a second start", () => {
  expect(nativeControls(view([])).startAction).toBe("processes");
  expect(nativeControls({ ...view([]), available: false })).toMatchObject({
    state: "unknown",
    startAction: undefined,
    showStartAll: false,
  });
  expect(nativeControls({ ...view([]), preparing: true })).toMatchObject({
    state: "preparing",
    startAction: undefined,
    showStartAll: false,
  });
  const watcher: ProcessView = {
    name: "dev:server",
    status: { state: "starting" },
    build: buildFixture({ errors: 1, problem: { message: "moved value", location: null } }),
    output: ["error[E0382]: moved value"],
  };
  expect(nativeControls(view([watcher]))).toMatchObject({
    state: "exited",
    startAction: undefined,
  });
});
test("a compiler error cannot obscure a manual domain server", () => {
  const local: Project = { ...project, manual_port: 3100 };
  const processes = projectProcesses(
    local,
    [
      {
        name: "dev:server",
        status: { state: "starting" },
        build: buildFixture({ errors: 1, problem: { message: "invalid input", location: null } }),
        output: ["error: invalid input", "[nodemon] app crashed"],
      },
      { name: "web", status: { state: "running" }, output: [] },
    ],
    [{ name: "web", command: "serve", port: 3100, serves_domain: true }],
  );
  expect(nativeControls({ project: local, processes, available: true }).state).toBe("running");
});
test("only Octane can be restarted from a PHP project", () => {
  const php = projectFixture();
  expect(nativeControls(view([], php)).startAction).toBeUndefined();
  expect(
    nativeControls({ ...view([], { ...php, octane: true }), octane: { state: "stopped" } })
      .startAction,
  ).toBe("octane");
});
test("pod journals prefer PHP and fall back when a selected member disappears", () => {
  const observed = fullProject();
  const initial = podJournal(observed, IDENTITY);
  expect(initial.active.role).toBe("php");
  const pod = initial.units.find((item) => item.role === "pod")!;
  expect(podJournal(observed, IDENTITY, pod.name).active.role).toBe("pod");
  expect(podJournal(observed, IDENTITY, "missing").active.role).toBe("php");
  expect(podJournal(null).active).toBeUndefined();
});
test("a missing observation is distinct from a project without any sites", () => {
  expect(projectIndicator("none")).toBe("unlinked");
  expect(projectIndicator("unknown")).toBe("unknown");
  expect(projectIndicator("removing")).toBe("removing");
});
