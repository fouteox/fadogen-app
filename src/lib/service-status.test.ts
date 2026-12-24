import { describe, expect, test } from "bun:test";
import { testI18n } from "@/test/render";
import { SERVICE_STATUS } from "@/types";
import {
  canRemoveVersion,
  getSupportBadge,
  getSupportNotice,
  getUpdateLabel,
  getVersionUpdateInfo,
  isServiceBusy,
} from "./service-status";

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

describe("what a PHP version row says of its update", () => {
  test.each([
    ["en", "Package update available"],
    ["fr", "Mise à jour du paquet disponible"],
  ])(
    "a rebuild of the installed patch reads in %s as a package update",
    async (language, label) => {
      const { t } = await testI18n(language);
      expect(getVersionUpdateInfo(t, "8.4.19", "8.4.19")).toBe(label);
    },
  );

  test("a newer patch shows the version change, which the row puts in parentheses", async () => {
    const { t } = await testI18n();
    expect(getVersionUpdateInfo(t, "8.4.17", "8.4.19")).toBe("8.4.17 → 8.4.19");
  });
});

describe("what an installed service says while Homebrew retires its major", () => {
  // PostgreSQL 14 as Homebrew dates it: deprecated on 2025-11-12, a year
  // before upstream support ends, and disabled on 2026-11-30.
  test.each([
    ["en", "en-US", "This version is deprecated: it stops receiving updates on Nov 30, 2026."],
    ["fr", "fr-FR", "Cette version est dépréciée : ses mises à jour s'arrêtent le 30 nov. 2026."],
  ])(
    "names in %s the day a deprecated version stops being updated",
    async (language, locale, notice) => {
      const { t } = await testI18n(language);
      expect(getSupportNotice(t, { state: "deprecated", updatesEndOn: "2026-11-30" }, locale)).toBe(
        notice,
      );
    },
  );

  test.each([
    ["en", "This version is deprecated and will stop receiving updates."],
    ["fr", "Cette version est dépréciée et ne recevra bientôt plus de mises à jour."],
  ])("names no day in %s when Homebrew announced none", async (language, notice) => {
    const { t } = await testI18n(language);
    expect(getSupportNotice(t, { state: "deprecated", updatesEndOn: null })).toBe(notice);
  });

  test.each([
    ["en", "en-US", "This version has received no updates since Nov 30, 2026."],
    ["fr", "fr-FR", "Cette version ne reçoit plus de mises à jour depuis le 30 nov. 2026."],
  ])(
    "names in %s the day an ended version stopped being updated",
    async (language, locale, notice) => {
      const { t } = await testI18n(language);
      expect(getSupportNotice(t, { state: "ended", since: "2026-11-30" }, locale)).toBe(notice);
    },
  );

  test("says nothing while the major is supported", async () => {
    const { t } = await testI18n();
    expect(getSupportNotice(t, { state: "supported" })).toBeNull();
  });
});

describe("the badge of a listed service while Homebrew retires its major", () => {
  test.each([
    ["en", "Deprecated", "End of life"],
    ["fr", "Dépréciée", "Fin de vie"],
  ])("tells in %s a deprecated major from an ended one", async (language, deprecated, ended) => {
    const { t } = await testI18n(language);
    expect(getSupportBadge(t, { state: "deprecated", updatesEndOn: null })).toBe(deprecated);
    expect(getSupportBadge(t, { state: "ended", since: "2026-11-30" })).toBe(ended);
  });

  test("wears none while the major is supported", async () => {
    const { t } = await testI18n();
    expect(getSupportBadge(t, { state: "supported" })).toBeNull();
  });
});

describe("the removal of a version", () => {
  const version = (name: string, is_installed: boolean) => ({ version: name, is_installed });

  test("is offered for each installed version while another one stays", () => {
    const versions = [version("8.3", true), version("8.4", true), version("8.5", false)];
    expect(["8.3", "8.4", "8.5"].map((name) => canRemoveVersion(versions, name))).toEqual([
      true,
      true,
      false,
    ]);
  });

  test("is not offered for the only installed version", () => {
    const versions = [version("8.3", false), version("8.4", true)];
    expect(canRemoveVersion(versions, "8.4")).toBe(false);
  });
});
