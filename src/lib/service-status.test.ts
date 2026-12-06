import { describe, expect, test } from "bun:test";
import { testI18n } from "@/test/render";
import { SERVICE_STATUS } from "@/types";
import { getSupportEndedNotice, getUpdateLabel, isServiceBusy } from "./service-status";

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

describe("what an installed service says of its published update", () => {
  test.each([
    ["en", "Package update available"],
    ["fr", "Mise à jour du paquet disponible"],
  ])(
    "a repackaged archive at the same version reads in %s as a package update",
    async (language, label) => {
      const { t } = await testI18n(language);
      expect(getUpdateLabel(t, "11.3.5", "11.3.5")).toBe(label);
    },
  );

  test("a newer release shows the version change", async () => {
    const { t } = await testI18n();
    expect(getUpdateLabel(t, "11.3.5", "11.3.6")).toBe("(11.3.5 → 11.3.6)");
  });
});

describe("what an installed service says once its upstream support ended", () => {
  test.each([
    [
      "en",
      "en-US",
      "Upstream support ended on Nov 12, 2025. This version no longer receives updates.",
    ],
    [
      "fr",
      "fr-FR",
      "Le support en amont a pris fin le 12 nov. 2025. Cette version ne reçoit plus de mises à jour.",
    ],
  ])("names the day in %s", async (language, locale, notice) => {
    const { t } = await testI18n(language);
    expect(getSupportEndedNotice(t, "2025-11-12", locale)).toBe(notice);
  });

  test("says nothing while the major is supported", async () => {
    const { t } = await testI18n();
    expect(getSupportEndedNotice(t, null)).toBeNull();
  });
});
