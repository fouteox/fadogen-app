import { expect, test } from "bun:test";
import { projectFixture } from "@/test/project";
import { projectOptions, sharingControls } from "./project-sharing";

test("only PHP projects offer a PHP version, including pods but excluding manual ports", () => {
  expect(projectOptions(projectFixture("container"))).toMatchObject({
    native: false,
    php: true,
    compiled: false,
  });
  expect(projectOptions({ ...projectFixture(), manual_port: 3000 }).php).toBe(false);
  for (const server of ["laravel-go", "laravel-rust"] as const) {
    expect(projectOptions({ ...projectFixture(), server })).toEqual({
      native: true,
      php: false,
      compiled: true,
      rust: server === "laravel-rust",
    });
  }
});
test("a new share requires a ready native project and a settled password", () => {
  expect(sharingControls("native", { status: "idle" }, true, false).canStart).toBe(true);
  expect(
    sharingControls("native", { status: "failed", error: "offline" }, true, false).canStart,
  ).toBe(true);
  expect(sharingControls("native", { status: "idle" }, true, true).canStart).toBe(false);
  expect(sharingControls("native", { status: "idle" }, false, false).canStart).toBe(false);
  expect(sharingControls("container", { status: "idle" }, true, false).canStart).toBe(false);
  for (const status of ["starting", "stopping"] as const) {
    expect(sharingControls("native", { status }, true, false)).toMatchObject({
      canStart: false,
      pending: true,
    });
  }
  expect(
    sharingControls("native", { status: "running", url: "https://preview.example" }, false, false),
  ).toMatchObject({ canStart: false, running: true });
});

test("an invitation requires a live tunnel, a ready server and verified credentials", () => {
  const running = { status: "running", url: "https://preview.example" } as const;
  expect(sharingControls("native", running, true, false).canInvite).toBe(true);
  expect(sharingControls("native", running, true, true).canInvite).toBe(false);
  expect(sharingControls("native", running, false, false).canInvite).toBe(false);
  expect(sharingControls("native", { status: "stopping" }, true, false).canInvite).toBe(false);
});
