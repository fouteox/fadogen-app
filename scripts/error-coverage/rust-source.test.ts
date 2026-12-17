import { expect, test } from "bun:test";
import { readErrorModule } from "./rust-source";

test("the error contract follows declared modules and preserves their cfg scope", () => {
  const files = new Map([
    [
      "root.rs",
      '// mod old;\nconst NOTE: &str = "mod ignored;";\nmod live;\n#[cfg(test)]\nmod examples;',
    ],
    ["root/live.rs", "impl ErrorInfo for Live {}"],
    ["root/examples.rs", "impl ErrorInfo for Fixture {}"],
    ["root/stale.rs", "impl ErrorInfo for Removed {}"],
  ]);
  const { source, files: included } = readErrorModule("root.rs", (path) => files.get(path));
  expect([...included]).toEqual(["root.rs", "root/live.rs", "root/examples.rs"]);
  expect(source).toContain("mod live {\nimpl ErrorInfo for Live {}");
  expect(source).toContain("#[cfg(test)]\nmod examples {\nimpl ErrorInfo for Fixture {}");
  expect(source).not.toContain("Removed");
});

test("a missing or ambiguous child cannot silently drop its errors", () => {
  for (const contents of [undefined, "impl ErrorInfo for Nested {}"]) {
    expect(() =>
      readErrorModule("root.rs", (path) => (path === "root.rs" ? "mod domain;" : contents)),
    ).toThrow("domain");
  }
});

test("a child of an inline module is resolved within that module", () => {
  const files = new Map([
    ["root.rs", "mod nested { mod domain; }"],
    ["root/nested/domain/mod.rs", "mod kinds;"],
    ["root/nested/domain/kinds.rs", "impl ErrorInfo for Live {}"],
    ["root/domain.rs", "impl ErrorInfo for Different {}"],
  ]);
  const { source } = readErrorModule("root.rs", (path) => files.get(path));
  expect(source).toContain("impl ErrorInfo for Live");
  expect(source).not.toContain("Different");
});
