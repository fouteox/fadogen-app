import { expect, test } from "bun:test";
import { projectFixture } from "@/test/project";
import type { ManualProcess, ProcessView } from "@/bindings";
import {
  buildDetails,
  projectProcesses,
  projectSearch,
  serverIndicator,
} from "./project-workspace";

test("an invalid target stays distinct from a missing search parameter", () => {
  expect(projectSearch({ space: "other", site: 9 })).toEqual({ space: undefined, site: "" });
  expect(projectSearch({ space: "production" }).site).toBeUndefined();
  expect(projectSearch({ site: ["first", "second"] }).site).toBe("");
  expect(projectSearch({ space: "production", site: "first" })).toEqual({
    space: "production",
    site: "first",
  });
});

test("the server always comes first, without inventing Vite or a queue on first launch", () => {
  const rust = { ...projectFixture(), server: "laravel-rust" as const };
  const manual: ManualProcess = {
    name: "worker",
    command: "npm run worker",
    port: null,
    serves_domain: false,
  };
  const empty = projectProcesses(rust, [], [manual]);
  expect(empty.rows.map((row) => row.name)).toEqual(["dev:server", "worker"]);
  expect(empty.live).toBe(false);
  const web: ProcessView = { name: "web", output: ["ready"], status: { state: "running" } };
  const custom = projectProcesses(
    { ...projectFixture(), server: "custom", manual_port: 3000 },
    [web],
    [{ ...manual, name: "web", port: 3000, serves_domain: true }],
  );
  expect(custom.rows).toEqual([web]);
  expect(custom.server).toBe(web);
  expect(custom.live).toBe(true);

  const failed: ProcessView = {
    name: "dev:server",
    output: ["error: invalid input"],
    status: { state: "exited", reason: "compiler error" },
  };
  const override = projectProcesses(
    { ...rust, manual_port: 3000 },
    [failed, web],
    [{ ...manual, name: "web", port: 3000, serves_domain: true }],
  );
  expect(override.server).toBe(web);
  expect(override.rows).toEqual([web, failed]);
  expect(override.details.problem?.message).toBe("invalid input");
  const waiting = projectProcesses({ ...rust, manual_port: 3000 }, [failed], []);
  expect(waiting.server).toBeUndefined();
  expect(waiting.rows).toEqual([failed]);
});

test("real Cargo counts do not pollute the journal or survive a new build", () => {
  const lines = ["   Compiling app v1.2.0", "    Building [===>    ] 7/40: app"];
  const details = buildDetails(lines);
  expect(details.output).toEqual([lines[0]]);
  expect(details.progress).toEqual({ done: 7, total: 40 });
  expect(serverIndicator("starting", details)).toBe("compiling");
  expect(serverIndicator("starting", buildDetails([]))).toBe("starting");
  expect(serverIndicator("stopped", details, true)).toBe("preparing");
  const done = buildDetails([
    ...lines,
    "    Finished dev profile in 13.1s",
    "     Running `target/debug/app`",
  ]);
  expect(done.duration).toBe("13.1s");
  expect(done.progress).toBeUndefined();
  expect(done.activity).toBeUndefined();
  expect(buildDetails(["Building [====] 4/4"]).progress).toBeUndefined();
});

test("Rust and Go errors include a copyable location and clear on a successful rebuild", () => {
  const rust = [
    "\x1b[31merror[E0308]\x1b[0m: mismatched types",
    "  --> src/main.rs:41:3",
    "error: could not compile app",
    "[nodemon] app crashed - waiting for file changes before starting...",
  ];
  const details = buildDetails(rust);
  expect(details.errors).toBe(1);
  expect(buildDetails([...rust, "error[E0425]: cannot find value"]).errors).toBe(2);
  expect(buildDetails([...rust, "[nodemon] restarting due to changes..."]).errors).toBe(0);
  expect(details.problem).toEqual({ message: "mismatched types", location: "src/main.rs:41:3" });
  expect(serverIndicator("starting", details)).toBe("exited");
  expect(serverIndicator("stopped", details)).toBe("stopped");
  expect(buildDetails([...rust, "[nodemon] restarting due to changes..."]).problem).toBeUndefined();
  const go = [".\\main.go:17:8: undefined: server"];
  expect(buildDetails(go).problem).toEqual({
    message: "undefined: server",
    location: ".\\main.go:17:8",
  });
  expect(buildDetails([...go, "running..."]).problem).toBeUndefined();
  expect(serverIndicator("running", buildDetails(["error: an ordinary runtime message"]))).toBe(
    "running",
  );
});

test("Air reports compilation without a fractional estimate and then waits for the port", () => {
  const lines = ["building...", "example.org/test"];
  const building = buildDetails(lines);
  expect(serverIndicator("starting", building)).toBe("compiling");
  expect(building.progress).toBeUndefined();
  const running = buildDetails([...lines, "running..."]);
  expect(serverIndicator("starting", running)).toBe("starting");
  expect(serverIndicator("running", running)).toBe("running");
  expect(
    serverIndicator(
      "starting",
      buildDetails(["Compiling shop", "building...", "main.go:1:5: undefined: shop"]),
    ),
  ).toBe("exited");
});
