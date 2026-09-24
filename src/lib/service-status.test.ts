import { describe, expect, test } from "bun:test";
import { SERVICE_STATUS } from "@/types";
import { isServiceBusy } from "./service-status";

const SETTLED_STATUSES = [SERVICE_STATUS.RUNNING, SERVICE_STATUS.STOPPED, SERVICE_STATUS.ERROR];

const INSTALLING_STATUSES = [
  SERVICE_STATUS.REQUESTED,
  SERVICE_STATUS.DOWNLOADING,
  SERVICE_STATUS.EXTRACTING,
  SERVICE_STATUS.INITIALIZING,
];

describe("the gestures of a database or a cache", () => {
  test("are grayed out while a project is being generated, whatever the service does", () => {
    // A native generation relies on the native instance it resolved, from
    // before its pipeline to its last migration.
    for (const status of SETTLED_STATUSES) {
      expect(isServiceBusy({ status, operating: false, projectGenerating: true })).toBe(true);
    }
  });

  test("are grayed out while the service installs", () => {
    for (const status of INSTALLING_STATUSES) {
      expect(isServiceBusy({ status, operating: false, projectGenerating: false })).toBe(true);
    }
  });

  test("are grayed out while one of its own operations runs", () => {
    expect(
      isServiceBusy({ status: SERVICE_STATUS.RUNNING, operating: true, projectGenerating: false }),
    ).toBe(true);
  });

  test("are offered on a settled service with nothing in flight", () => {
    for (const status of SETTLED_STATUSES) {
      expect(isServiceBusy({ status, operating: false, projectGenerating: false })).toBe(false);
    }
  });

  test("are offered for a service not listed yet", () => {
    expect(isServiceBusy({ status: undefined, operating: false, projectGenerating: false })).toBe(
      false,
    );
  });
});
