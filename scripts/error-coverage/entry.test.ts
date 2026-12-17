import { expect, test } from "bun:test";
import { entryFile, runtimeImports } from "./entry";

test("the module entry follows HTML syntax and ignores commented and inline decoys", () => {
  expect(
    entryFile(`
    <!-- <script type="module" src="/src/old.ts"></script> -->
    <script>const text = '<script type="module" src="/src/fake.ts">';</script>
    <SCRIPT SRC='/src/live.tsx' TYPE=module></SCRIPT>
  `),
  ).toBe("src/live.tsx");
});

test("data attributes do not turn an ordinary script into the application entry", () => {
  expect(entryFile('<script data-type="module" data-src="/src/dead.ts"></script>')).toBeNull();
});

test("multiple active module entries are ambiguous", () => {
  expect(
    entryFile(`
    <script type="module" src="/src/main.tsx"></script>
    <script src='/src/other.ts' type=module></script>
  `),
  ).toBeNull();
});

test("only static runtime dependencies participate in the startup graph", () => {
  expect(
    runtimeImports(
      `
    import type { Config } from "./config";
    import { type Foo } from "./types";
    import "./init";
    const text = 'import "./dead";';
    import("./lazy");
    import {
      type Info, run
    } from './run';
    run();
  `,
      "tsx",
    ),
  ).toEqual(["./init", "./run"]);
});
