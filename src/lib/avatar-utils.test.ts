import { describe, expect, test } from "bun:test";

import { getKeyInitials } from "./avatar-utils";

describe("getKeyInitials", () => {
  test("reads past the prefix every member key shares", () => {
    expect(getKeyInitials("age1pq1xk9qhz")).toBe("XK");
  });

  test("keys that share the prefix still get distinct initials", () => {
    expect(getKeyInitials("age1pq1ab")).not.toBe(getKeyInitials("age1pq1cd"));
  });

  test("a key without the prefix keeps its own first characters", () => {
    expect(getKeyInitials("zz9")).toBe("ZZ");
  });
});
