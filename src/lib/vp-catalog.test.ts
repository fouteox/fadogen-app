import { describe, expect, test } from "bun:test";
import type { VpEnvList } from "@/bindings";
import type { VpEnvListRemote } from "@/types";
import { buildVpCatalog, VP_COMPONENTS } from "@/lib/vp-catalog";

// Trimmed from `vp env list --json` and `vp env list-remote --json --sort desc`
// as printed by vite-plus 0.3.1 on a machine with Node.js 24.20.0 and pnpm
// 10.33.0 installed.
const installed: VpEnvList = {
  node: [{ version: "24.20.0", default: false }],
  package_managers: {
    npm: [],
    pnpm: [{ version: "10.33.0", default: true }],
    yarn: [],
    bun: [{ version: "1.3.14", default: false }],
  },
};

const remote: VpEnvListRemote = {
  node: [
    { version: "26.8.2", lts: null, latest: true },
    { version: "26.8.1", lts: null, latest: false },
    { version: "25.9.0", lts: null, latest: false },
    { version: "24.21.0", lts: "Krypton", latest: false },
    { version: "24.20.0", lts: "Krypton", latest: false },
    { version: "22.22.1", lts: "Jod", latest: false },
  ],
  package_managers: {
    npm: [{ version: "12.0.2", lts: null, latest: true }],
    pnpm: [
      { version: "12.4.1", lts: null, latest: true },
      { version: "10.33.0", lts: null, latest: false },
      { version: "10.32.0", lts: null, latest: false },
    ],
    yarn: [{ version: "4.18.0", lts: null, latest: true }],
    bun: [
      { version: "1.4.2", lts: null, latest: true },
      { version: "1.3.14", lts: null, latest: false },
    ],
  },
};

describe("buildVpCatalog", () => {
  const catalog = buildVpCatalog(installed, remote);

  test("covers every component vp manages", () => {
    expect(Object.keys(catalog).sort()).toEqual([...VP_COMPONENTS].sort());
  });

  test("lists one row per major line, newest first, with installed rows kept as is", () => {
    expect(catalog.node.map((row) => row.version)).toEqual([
      "26.8.2",
      "25.9.0",
      "24.20.0",
      "22.22.1",
    ]);
    expect(catalog.node.map((row) => row.isInstalled)).toEqual([false, false, true, false]);
  });

  test("offers the newest version of the major as an update for an older installed one", () => {
    const node24 = catalog.node.find((row) => row.version === "24.20.0");
    expect(node24?.updateTo).toBe("24.21.0");
    const bun = catalog.bun.find((row) => row.isInstalled);
    expect(bun?.version).toBe("1.3.14");
    expect(bun?.updateTo).toBe("1.4.2");
  });

  test("has no update for an installed version that is the newest of its major", () => {
    const pnpm10 = catalog.pnpm.find((row) => row.version === "10.33.0");
    expect(pnpm10?.updateTo).toBeNull();
  });

  test("carries the LTS codename of the major line", () => {
    expect(catalog.node.map((row) => row.lts)).toEqual([null, null, "Krypton", "Jod"]);
    expect(catalog.pnpm.every((row) => row.lts === null)).toBe(true);
  });

  test("keeps the explicit default flag", () => {
    expect(catalog.pnpm.find((row) => row.version === "10.33.0")?.isDefault).toBe(true);
    expect(catalog.node.every((row) => !row.isDefault)).toBe(true);
  });

  test("lists package managers with nothing installed as installable only", () => {
    expect(catalog.npm).toEqual([
      { version: "12.0.2", isInstalled: false, isDefault: false, lts: null, updateTo: null },
    ]);
    expect(catalog.yarn.map((row) => row.version)).toEqual(["4.18.0"]);
  });

  test("still lists installed versions when the registry is unreachable", () => {
    const offline = buildVpCatalog(installed, undefined);
    expect(offline.node).toEqual([
      { version: "24.20.0", isInstalled: true, isDefault: false, lts: null, updateTo: null },
    ]);
    expect(offline.npm).toEqual([]);
  });

  test("is empty when vp is not installed", () => {
    const empty = buildVpCatalog(undefined, undefined);
    expect(Object.values(empty).every((rows) => rows.length === 0)).toBe(true);
  });
});
