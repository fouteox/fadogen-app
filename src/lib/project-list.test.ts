import { canStartPod, octaneRowState, rowActions } from "./project-list";
import { expect, test } from "bun:test";
import type { PhpVersion, ProjectActivity } from "@/types";
import { linked as site } from "@/test/production";
import { project } from "@/test/project";
import { fullProject, IDENTITY, projectUnit } from "@/test/units";
import {
  serverActivity,
  phpRowState,
  podRowState,
  processRowState,
  projectLinks,
  projectListSearch,
  visibleProjects,
} from "./project-list";

test("links distinguish no team data, no link, and a pending removal among several sites", () => {
  expect(projectLinks(project.id).state).toBe("unknown");
  expect(projectLinks(project.id, [{ ...site, removed: true }]).state).toBe("none");
  expect(projectLinks("another", [site]).state).toBe("none");
  expect(projectLinks(project.id, [site])).toEqual({
    state: "linked",
    domains: [site.configuration.domain],
  });
  const previews = { ...site, id: "previews", environment: "preview" as const };
  expect(projectLinks(project.id, [previews]).state).toBe("none");
  expect(projectLinks(project.id, [site, previews]).domains).toEqual([site.configuration.domain]);
  const anotherSite = {
    ...site,
    id: "second",
    removalRequested: true,
    configuration: { ...site.configuration, domain: "second.example.org" },
  };
  expect(projectLinks(project.id, [site, anotherSite])).toEqual({
    state: "removing",
    pendingDomains: ["second.example.org"],
    domains: [site.configuration.domain, "second.example.org"],
  });
});

test("a missing or failed snapshot never offers to start an already running process", () => {
  expect(processRowState(undefined, false)).toBe("unknown");
  expect(processRowState({ state: "running" }, false)).toBe("unknown");
  expect(processRowState(undefined, true)).toBe("stopped");
  expect(processRowState({ state: "exited", reason: "unavailable" }, true)).toBe("failed");
  expect(processRowState({ state: "starting" }, true)).toBe("starting");
  expect(processRowState({ state: "running" }, true)).toBe("running");
});

test("the PHP indicator follows the configured version and its FPM status", () => {
  const versions: PhpVersion[] = [
    {
      version: "8.5",
      short: "85",
      is_default: true,
      is_installed: true,
      installed_patch: "8.5.0",
      latest_patch: null,
      update_available: false,
      fpm_status: "running",
    },
  ];
  versions.push({
    ...versions[0],
    version: "8.4",
    short: "84",
    is_default: false,
    fpm_status: "stopped",
  });
  expect(phpRowState(project, versions)).toBe("served");
  expect(phpRowState({ ...project, php_version: "8.4" }, versions)).toBe("stopped");
  expect(phpRowState({ ...project, php_version: "8.3" }, versions)).toBe("unknown");
});

test("the container must own a running pod and PHP member before offering Open site", () => {
  expect(podRowState(null, IDENTITY)).toBe("unknown");
  expect(podRowState(fullProject(), "unrelated")).toBe("unknown");
  expect(podRowState(fullProject(), IDENTITY)).toBe("running");
  const pod = projectUnit("app", "pod");
  expect(podRowState([pod], IDENTITY)).toBe("unknown");
  expect(
    podRowState([pod, projectUnit("app-php", "php", IDENTITY, { active: false })], IDENTITY),
  ).toBe("failed");
  expect(podRowState([{ ...pod, active: false }], IDENTITY)).toBe("failed");
  expect(podRowState([{ ...pod, active: false, desiredActive: false }], IDENTITY)).toBe("stopped");
});

test("a running sibling is never evidence that the site can be opened", () => {
  const activity: ProjectActivity = {
    compiled: { state: "exited", reason: "compile error" },
    ports: { 3000: { state: "running" }, 4000: { state: "stopped" } },
  };
  const manual = { ...project, manual_port: 3000 };
  expect(serverActivity({ ...project, server: "laravel-rust" }, activity)?.state).toBe("exited");
  expect(
    serverActivity({ ...project, server: "laravel-go" }, { ...activity, compiled: null }),
  ).toBeUndefined();
  expect(serverActivity({ ...manual, server: "laravel-rust" }, activity)?.state).toBe("running");
  expect(
    serverActivity(
      { ...manual, server: "laravel-go", manual_port: 4000 },
      { ...activity, compiled: { state: "running" } },
    )?.state,
  ).toBe("stopped");
  expect(serverActivity(manual, activity)?.state).toBe("running");
  expect(serverActivity({ ...manual, manual_port: 4000 }, activity)?.state).toBe("stopped");
  expect(serverActivity({ ...manual, manual_port: 5000 }, activity)).toBeUndefined();
  expect(serverActivity(project, activity)).toBeUndefined();
  expect(serverActivity({ ...manual, mode: "container" }, activity)).toBeUndefined();
});

test("site shortcuts wait for a live server and leave consent on the project page", () => {
  expect(rowActions("starting", false, true, true)).toMatchObject({
    primary: "open",
    stop: true,
    openDisabled: true,
  });
  expect(rowActions("running", true, true, true).openDisabled).toBe(true);
  expect(rowActions("served", false, false, false)).toMatchObject({
    primary: "open",
    openDisabled: false,
    stop: false,
  });
  expect(rowActions("stopped", true, true, false).displayState).toBe("preparing");
  expect(rowActions("failed", false, true, false).primary).toBe("start");
  expect(rowActions("unknown", false, true, true).primary).toBe("details");
  expect(rowActions("stopped", false, false, false).primary).toBe("details");
  expect(octaneRowState()).toBe("unknown");
  expect(octaneRowState({ state: "off" })).toBe("unknown");
  expect(octaneRowState({ state: "exited", status: "exit 1", output: [] })).toBe("failed");
  const pod: import("@/bindings").ProjectPodState = {
    switchedOn: false,
    identity: IDENTITY,
    copyDue: { database: true, cache: false },
    carriesSchemaDump: false,
  };
  expect(canStartPod(pod)).toBe(false);
  expect(canStartPod({ ...pod, copyDue: { database: false, cache: false } })).toBe(true);
  expect(
    canStartPod({ ...pod, switchedOn: true, copyDue: { database: false, cache: false } }),
  ).toBe(false);
});

test("the project list accepts only an explicit opt-in and keeps the original ordering", () => {
  expect(projectListSearch({ folders: true })).toEqual({ folders: true });
  for (const folders of [undefined, false, 1, "true", "false", null, []]) {
    expect(projectListSearch({ folders })).toEqual({});
  }
  const folder = { ...project, id: "photos", unrecognized: true };
  const custom = { ...project, id: "frontend", server: "custom" as const };
  const entries = [folder, custom, project];
  expect(visibleProjects(entries, false)).toEqual({ projects: [custom, project], folderCount: 1 });
  expect(visibleProjects(entries, true)).toEqual({ projects: entries, folderCount: 1 });
  expect(visibleProjects([], false)).toEqual({ projects: [], folderCount: 0 });
});

test("a folder linked to a deployment stays visible until the link is removed", () => {
  const entries = [{ ...project, unrecognized: true }];
  for (const link of [
    site,
    { ...site, environment: "preview" as const },
    { ...site, removalRequested: true },
  ]) {
    expect(visibleProjects(entries, false, [link])).toEqual({ projects: entries, folderCount: 0 });
  }
  expect(visibleProjects(entries, false, [{ ...site, removed: true }])).toEqual({
    projects: [],
    folderCount: 1,
  });
});
