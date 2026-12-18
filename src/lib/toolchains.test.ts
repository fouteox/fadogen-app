import { expect, test } from "bun:test";
import { project } from "@/test/project";
import { DEV_MODE, type Project } from "@/types";
import { toolchainProjects } from "./toolchains";

test("language pages list supported native projects in natural order without reordering the cache", () => {
  const rust: Project = { ...project, id: "rust", name: "app10", server: "laravel-rust" };
  const earlier: Project = { ...rust, id: "second", name: "app2" };
  const go: Project = { ...project, id: "go", server: "laravel-go" };
  const container: Project = { ...go, id: "pod", mode: DEV_MODE.CONTAINER };
  const projects = [rust, go, project, earlier, container];
  expect(toolchainProjects(projects, "rust")).toEqual([earlier, rust]);
  expect(toolchainProjects(projects, "go")).toEqual([go]);
  expect(projects).toEqual([rust, go, project, earlier, container]);
});
