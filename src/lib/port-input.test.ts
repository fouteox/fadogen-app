import { expect, test } from "bun:test";
import { parsePort } from "./port-input";

test("only complete decimal TCP ports are accepted", () => {
  for (const invalid of ["", "-1", "0", "65536", "1.5", "1e2", "80abc"]) {
    expect(parsePort(invalid)).toBeNull();
  }
  expect(parsePort("1")).toBe(1);
  expect(parsePort("03306")).toBe(3306);
  expect(parsePort("65535")).toBe(65535);
});
