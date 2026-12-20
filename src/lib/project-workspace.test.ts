import { expect, test } from "bun:test";
import { buildFixture, projectFixture } from "@/test/project";
import type { ManualProcess, ProcessView } from "@/types";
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
    build: buildFixture({ errors: 1, problem: { message: "invalid input", location: null } }),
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

test("compiler state comes from the supervisor even after the journal rotates", () => {
  const row: ProcessView = {
    name: "dev:server",
    status: { state: "starting" },
    output: ["unrelated"],
    build: buildFixture({ activity: "shop", progress: { done: 7, total: 40 } }),
  };
  expect(serverIndicator("starting", buildDetails(row))).toBe("compiling");
  expect(buildDetails(row).progress).toEqual({ done: 7, total: 40 });
  expect(serverIndicator("stopped", buildDetails(row), true)).toBe("preparing");
  const go = buildDetails({ ...row, build: buildFixture({ activity: "" }) });
  expect(serverIndicator("starting", go)).toBe("compiling");
  expect(go.progress).toBeUndefined();
  const waiting = buildDetails({
    ...row,
    build: buildFixture({ duration: "13.1s" }),
    output: ["Compiling old", "error: old", "\x1b[31mready\x1b[0m"],
  });
  expect(serverIndicator("starting", waiting)).toBe("starting");
  expect(waiting.duration).toBe("13.1s");
  expect(waiting.output.at(-1)).toBe("ready");
  expect(waiting.problem).toBeUndefined();
});

test("PHP tools exist before their first launch, without a second HTTP server", () => {
  const php = projectFixture();
  const detected = ["dev:vite", "dev:queue", "dev:scheduler"];
  const started = { name: "dev:vite", status: { state: "running" }, output: ["ready"] } as const;
  const { rows, server, live } = projectProcesses(
    php,
    [{ ...started, output: ["ready"] }],
    [],
    detected,
  );
  expect(rows.map((p) => p.name)).toEqual(detected);
  expect(rows[1].status.state).toBe("stopped");
  expect(rows[0].output).toEqual(["ready"]);
  expect(server).toBeUndefined();
  expect(live).toBe(true);
});

test("a new plan drops obsolete actions but retains any live or paused process", () => {
  const php = projectFixture();
  const views: ProcessView[] = [
    { name: "dev:queue", status: { state: "exited", reason: "offline" }, output: [] },
    { name: "dev:horizon", status: { state: "stopped" }, output: [] },
    { name: "dev:vite", status: { state: "paused" }, output: [] },
    { name: "dev:scheduler", status: { state: "running" }, output: [] },
  ];
  const result = projectProcesses(php, views, [], []);
  expect(result.rows.map((row) => row.name)).toEqual(["dev:vite", "dev:scheduler"]);
  expect(result.live).toBe(true);
});
