import { expect, test } from "bun:test";
import type { ProcessView, Project } from "@/bindings";
import { projectFixture } from "@/test/project";
import { projectProcesses } from "./project-workspace";
import { processJournal } from "./process-journal";

const project: Project = { ...projectFixture(), server: "laravel-rust" };
const queue: ProcessView = { name: "dev:queue", status: { state: "running" }, output: ["job"] };
const server: ProcessView = {
  name: "dev:server",
  status: { state: "starting" },
  output: ["Compiling shop", "Building [==>  ] 2/5: shop"],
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
