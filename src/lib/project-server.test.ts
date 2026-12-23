import { expect, test } from "bun:test";
import { DEV_MODE } from "@/types";
import { hasProjectProcesses, isServedByPhp } from "./project-server";

const { NATIVE, CONTAINER } = DEV_MODE;

test.each([
  [NATIVE, "php", null, false, true],
  [NATIVE, "custom", null, false, true],
  [NATIVE, "custom", 3000, false, false],
  [NATIVE, "php", 3000, false, false],
  [NATIVE, "laravel-go", null, true, false],
  [NATIVE, "laravel-rust", null, true, false],
  [NATIVE, "laravel-go", 3000, true, false],
  // A pod carries its own PHP, whatever the project was served by natively.
  [CONTAINER, "php", null, false, true],
  [CONTAINER, "custom", 3000, false, true],
  [CONTAINER, "laravel-go", null, false, false],
  [CONTAINER, "laravel-rust", null, false, false],
] as const)("%s, %s, port %p: processes %p, PHP %p", (mode, server, manual_port, own, php) => {
  const project = { mode, server, manual_port };
  expect(hasProjectProcesses(project)).toBe(own);
  expect(isServedByPhp(project)).toBe(php);
});
