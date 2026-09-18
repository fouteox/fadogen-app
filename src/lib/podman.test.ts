import { describe, expect, test } from "bun:test";
import { shownMachineState } from "./podman";

describe("the Machine state the dashboard shows", () => {
  test("is the polled state on a host that has a Machine", () => {
    expect(shownMachineState({ hasMachine: true, machine: "stopped" }, null)).toBe("stopped");
  });

  test("lets a reconciliation phase win over the polled state", () => {
    expect(shownMachineState({ hasMachine: true, machine: "absent" }, "creating")).toBe("creating");
  });

  test("stays unknown while the Machine could not be observed", () => {
    expect(shownMachineState({ hasMachine: true, machine: null }, null)).toBeNull();
  });

  test("is nothing on a host without a Machine", () => {
    expect(shownMachineState({ hasMachine: false, machine: null }, null)).toBeNull();
  });

  test("is nothing on a host without a Machine, whatever phase an event claims", () => {
    expect(shownMachineState({ hasMachine: false, machine: null }, "starting")).toBeNull();
  });

  test("is nothing before the first status lands", () => {
    expect(shownMachineState(null, "starting")).toBeNull();
  });
});
