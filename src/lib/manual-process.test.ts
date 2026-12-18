import { expect, test } from "bun:test";
import type { ManualProcess, ProcessView } from "@/bindings";
import { manualProcessEdit } from "./manual-process";

const original: ManualProcess = {
  name: "API",
  command: "npm run dev",
  port: 3000,
  serves_domain: true,
};
const draft = { ...original, name: " API ", command: " npm run dev ", port: "03000" };
const view: ProcessView = { name: original.name, status: { state: "running" }, output: [] };

test("equivalent process edits preserve the running record and its log", () => {
  expect(manualProcessEdit(draft, original, [view])).toEqual({
    process: original,
    unchanged: true,
    invalidPort: false,
    stopsProcess: false,
  });
  const noPort = { ...original, port: null, serves_domain: false };
  expect(manualProcessEdit({ ...noPort, port: "" }, noPort).unchanged).toBe(true);
  const invalid = manualProcessEdit({ ...noPort, port: "0" }, noPort);
  expect(invalid.invalidPort).toBe(true);
  expect(invalid.unchanged).toBe(false);
});

test("each change can stop the existing process even after a rename", () => {
  for (const patch of [
    { name: "new" },
    { command: "npm run watch" },
    { port: "3001" },
    { serves_domain: false },
  ]) {
    const next = { ...draft, ...patch };
    expect(manualProcessEdit(next, original, [view]).stopsProcess).toBe(true);
    expect(manualProcessEdit(next, original, []).stopsProcess).toBe(false);
    expect(manualProcessEdit(next, undefined, [view]).stopsProcess).toBe(false);
  }
  const next = { ...draft, name: "new" };
  for (const state of ["starting", "running", "paused", "stopped"] as const) {
    const row: ProcessView = { ...view, status: { state } };
    expect(manualProcessEdit(next, original, [row]).stopsProcess).toBe(state !== "stopped");
  }
  expect(manualProcessEdit(next, original).stopsProcess).toBe(true);
});
