import { describe, expect, test } from "bun:test";
import { SETUP_STEPS, selectSteps } from "./setup-selection";

describe("selectSteps", () => {
  test("sets up every resource without arguments", () => {
    expect(selectSteps([])).toEqual([...SETUP_STEPS]);
  });

  test("keeps the named resources, in the order of a full run", () => {
    expect(selectSteps(["--only", "cloudflared,caddy,mailpit"])).toEqual([
      "caddy",
      "mailpit",
      "cloudflared",
    ]);
    expect(selectSteps(["--only=php"])).toEqual(["php"]);
  });

  test("refuses an unknown resource, an empty list or another argument", () => {
    expect(() => selectSteps(["--only", "caddy,nginx"])).toThrow("unknown resource nginx");
    expect(() => selectSteps(["--only="])).toThrow("names no resource");
    expect(() => selectSteps(["--only", "caddy,"])).toThrow("names no resource");
    expect(() => selectSteps(["--only"])).toThrow("comma-separated");
    expect(() => selectSteps(["--onyl", "caddy"])).toThrow("unknown argument --onyl");
  });
});
