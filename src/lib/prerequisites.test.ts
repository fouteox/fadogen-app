import { describe, expect, test } from "bun:test";
import type { AvailableServiceVersion } from "@/bindings";
import type { ServiceVersionInfo } from "@/types";
import { findOutdatedDatastores } from "./prerequisites";

function makeInstalled(serviceType: string, major: string, id?: string): ServiceVersionInfo {
  return {
    id: id ?? `${serviceType}-${major}`,
    serviceType: serviceType as ServiceVersionInfo["serviceType"],
    category: "database",
    displayName: serviceType,
    major,
    minor: `${major}.0.0`,
    port: 3306,
    autoStart: true,
    status: "stopped",
    installedAt: "",
    latestMinor: null,
    updateAvailable: false,
    support: { state: "supported" },
  };
}

function makeAvailable(
  serviceType: string,
  major: string,
  isInstalled: boolean,
): AvailableServiceVersion {
  return {
    serviceType: serviceType as AvailableServiceVersion["serviceType"],
    category: "database",
    displayName: serviceType,
    major,
    latest: `${major}.0.0`,
    isInstalled,
  };
}

describe("findOutdatedDatastores", () => {
  test("empty when highest version is installed", () => {
    const databases = [makeInstalled("mariadb", "12", "mariadb-12")];
    const available = [
      makeAvailable("mariadb", "10", false),
      makeAvailable("mariadb", "11", false),
      makeAvailable("mariadb", "12", true),
    ];

    const result = findOutdatedDatastores(["mariadb"], databases, [], available);
    expect(result).toHaveLength(0);
  });

  test("empty when nothing installed (backend handles missing)", () => {
    const available = [
      makeAvailable("mariadb", "10", false),
      makeAvailable("mariadb", "11", false),
      makeAvailable("mariadb", "12", false),
    ];

    const result = findOutdatedDatastores(["mariadb"], [], [], available);
    expect(result).toHaveLength(0);
  });

  test("outdated when a newer version exists", () => {
    const databases = [makeInstalled("mariadb", "10", "mariadb-10")];
    const available = [
      makeAvailable("mariadb", "10", true),
      makeAvailable("mariadb", "11", false),
      makeAvailable("mariadb", "12", false),
    ];

    const result = findOutdatedDatastores(["mariadb"], databases, [], available);
    expect(result).toHaveLength(1);
    expect(result[0].serviceType).toBe("mariadb");
    expect(result[0].latestAvailable.major).toBe("12");
  });

  test("empty when only older versions are not installed", () => {
    const databases = [makeInstalled("mariadb", "12", "mariadb-12")];
    const available = [
      makeAvailable("mariadb", "10", false),
      makeAvailable("mariadb", "11", false),
      makeAvailable("mariadb", "12", true),
    ];

    const result = findOutdatedDatastores(["mariadb"], databases, [], available);
    expect(result).toHaveLength(0);
  });

  test("numeric sorting: major '9' is less than '10'", () => {
    const databases = [makeInstalled("mysql", "9", "mysql-9")];
    const available = [makeAvailable("mysql", "9", true), makeAvailable("mysql", "10", false)];

    const result = findOutdatedDatastores(["mysql"], databases, [], available);
    expect(result).toHaveLength(1);
    expect(result[0].latestAvailable.major).toBe("10");
  });
});
