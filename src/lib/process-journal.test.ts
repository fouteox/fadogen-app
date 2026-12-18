import { expect, test } from "bun:test";
import type { ProcessView, Project } from "@/bindings";
import { buildFixture, projectFixture } from "@/test/project";
import { projectProcesses } from "./project-workspace";
import { observeJournal, processJournal } from "./process-journal";

const project: Project = { ...projectFixture(), server: "laravel-rust" };
const queue: ProcessView = { name: "dev:queue", status: { state: "running" }, output: ["job"] };
const server: ProcessView = {
  name: "dev:server",
  status: { state: "starting" },
  output: ["Compiling shop"],
  build: buildFixture({ activity: "shop", progress: { done: 2, total: 5 } }),
};
const journal = (rows: ProcessView[], chosen?: string, p = project) =>
  processJournal({ project: p, ...projectProcesses(p, rows, []), phpState: "running" }, chosen);

test("losing the selected process returns to the server and its filtered output", () => {
  const view = journal([server], queue.name);
  expect(view.selected.name).toBe(server.name);
  expect(view.output).toEqual(["Compiling shop"]);
  expect(view.progress).toEqual({ done: 2, total: 5 });
  expect(view.working).toBe(true);
  expect(view.canControl).toBe(false);
});
test("PHP has its own first pane without taking a worker's logs or controls", () => {
  const p = projectFixture();
  const view = journal([queue], undefined, p);
  expect(view.selected).toEqual({ name: "dev:php", state: "running" });
  expect(view.output).toEqual([]);
  expect(view.canControl).toBe(false);
  expect(journal([queue], queue.name, p).output).toEqual(["job"]);
});
test("diagnostics replace build progress only for the failed server", () => {
  const failed = {
    ...server,
    build: buildFixture({
      errors: 1,
      problem: { message: "missing name", location: "src/main.rs:3:8" },
    }),
    output: [...server.output, "error[E0425]: missing name", " --> src/main.rs:3:8"],
  };
  const view = journal([failed, queue]);
  expect(view.state).toBe("exited");
  expect(view.working).toBe(false);
  expect(view.progress).toBeUndefined();
  expect(view.problem?.location).toBe("src/main.rs:3:8");
  const worker = journal([failed, queue], queue.name);
  expect(worker.problem).toBeUndefined();
  expect(worker.canControl).toBe(true);
  expect(worker.output).toEqual(queue.output);
});

test("every process keeps its own start across phases and resets on the next attempt", () => {
  const name = "dev:server";
  const first = observeJournal(
    {
      starts: new Map(),
      snapshots: new Map(),
      offsets: new Map([
        [name, 90],
        ["queue", 40],
      ]),
    },
    [
      { name, state: "preparing" },
      { name: "queue", state: "running" },
    ],
    1200,
    1000,
  );
  expect(first.starts.get(name)).toBe(1000);
  expect(first.offsets.has(name)).toBe(false);
  expect(first.offsets.get("queue")).toBe(40);
  first.offsets.set(name, 70);
  const compiling = observeJournal(
    first,
    [
      { name, state: "compiling" },
      { name: "queue", state: "starting" },
    ],
    5000,
  );
  expect(compiling.starts.get(name)).toBe(1000);
  expect(compiling.starts.get("queue")).toBe(5000);
  expect(compiling.offsets.get(name)).toBe(70);
  const binding = observeJournal(compiling, [{ name, state: "starting" }], 7000);
  expect(binding.starts.get(name)).toBe(1000);
  expect(binding.starts.has("queue")).toBe(false);
  const done = observeJournal(binding, [{ name, state: "running" }], 9000);
  expect(done.starts.size).toBe(0);
  const fresh = observeJournal(done, [{ name, state: "compiling" }], 10000);
  expect(fresh.starts.get(name)).toBe(10000);
  expect(fresh.offsets.has(name)).toBe(false);
});

test("opening mid-build uses the actual start and a missed watcher restart resets only its journal", () => {
  const panes = [{ name: "dev:server", state: "compiling" as const }];
  const initial = observeJournal(
    { starts: new Map(), offsets: new Map(), snapshots: new Map() },
    panes,
    50000,
    undefined,
    13000,
  );
  expect(initial.starts.get("dev:server")).toBe(13000);
  initial.offsets.set("dev:server", 10);
  initial.snapshots.set("dev:server", ["old"]);
  const next = observeJournal(initial, panes, 53000, undefined, 51000);
  expect(next.starts.get("dev:server")).toBe(51000);
  expect(next.snapshots.size).toBe(0);
  expect(next.offsets.size).toBe(0);
  expect(observeJournal(next, panes, 55000, undefined, 51000)).toBe(next);
});
