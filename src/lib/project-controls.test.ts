import { expect, test } from "bun:test";
import type { ProcessView, Project } from "@/types";
import { buildFixture, projectFixture } from "@/test/project";
import { fullProject, IDENTITY, projectUnit } from "@/test/units";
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

test.each(["rust", "go"] as const)(
  "the %s journal follows the build until the app listens",
  (role) => {
    const units = [
      projectUnit("pod", "pod"),
      projectUnit("cache", "cache"),
      projectUnit("app", role),
    ];
    const building = podJournal(units, IDENTITY, undefined, false);
    expect(building.active.role).toBe(role);
    expect(building.state).toBe("starting");
    expect(podJournal(units, IDENTITY, undefined, true).state).toBe("running");
    expect(
      podJournal(
        [...units.slice(0, 2), projectUnit("app", role, IDENTITY, { active: false })],
        IDENTITY,
        undefined,
        false,
      ).state,
    ).toBe("failed");
  },
);
