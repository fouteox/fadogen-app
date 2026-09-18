import { describe, expect, test } from "bun:test";
import { DEV_MODE } from "@/types";
import { membersOwedTheirData } from "./copy-due";

describe("the members a project's page warns about", () => {
  test("are those whose copy-due token stands, database first", () => {
    expect(membersOwedTheirData(DEV_MODE.CONTAINER, { database: true, cache: true })).toEqual([
      "database",
      "cache",
    ]);
    expect(membersOwedTheirData(DEV_MODE.CONTAINER, { database: false, cache: true })).toEqual([
      "cache",
    ]);
  });

  test("are none once every copy has landed", () => {
    expect(membersOwedTheirData(DEV_MODE.CONTAINER, { database: false, cache: false })).toEqual([]);
  });

  test("are none while the recorded state is not read", () => {
    expect(membersOwedTheirData(DEV_MODE.CONTAINER, null)).toEqual([]);
  });

  test("are none for a native project, whose next entry copies anyway", () => {
    // A token written by an entry that was refused right after it is
    // harmless: nothing is owed to a pod the project does not run in.
    expect(membersOwedTheirData(DEV_MODE.NATIVE, { database: true, cache: true })).toEqual([]);
  });
});
