import { describe, expect, test } from "bun:test";
import type { UnitRole } from "@/types";
import { catalogUnit, fullProject, projectUnit as unit } from "@/test/units";
import { testI18n } from "@/test/render";
import {
  catalogUnits,
  memberTone,
  projectUnitPanel,
  toggleOpenService,
  unitRoleLabel,
  unitTone,
} from "./units";

async function translator(language: string) {
  const i18n = await testI18n(language);
  return i18n.t.bind(i18n);
}

describe("naming a project's Units", () => {
  test.each([
    [
      "en",
      ["Pod", "PHP", "Laravel Rust", "Laravel Go", "Database", "Cache", "Typesense", "Garage"],
    ],
    [
      "fr",
      [
        "Pod",
        "PHP",
        "Laravel Rust",
        "Laravel Go",
        "Base de données",
        "Cache",
        "Typesense",
        "Garage",
      ],
    ],
  ])("names the pod and every member it can carry in %s", async (language, expected) => {
    const t = await translator(language);
    const roles: UnitRole[] = [
      "pod",
      "php",
      "rust",
      "go",
      "database",
      "cache",
      "typesense",
      "garage",
    ];
    expect(roles.map((role) => unitRoleLabel(t, role))).toEqual(expected);
  });
});

describe("how an observed Unit reads", () => {
  test("running is running", () => {
    expect(unitTone(unit("s", "pod"))).toBe("active");
  });

  test("a Unit meant to run and found inactive has failed", () => {
    expect(unitTone(unit("s", "php", "a1b2c3d4", { active: false }))).toBe("failed");
  });

  test("a member down under a running pod is a failure, under a down pod is not", () => {
    // A member cannot run without its pod: while the pod is down, switched
    // off or enabled and not started yet, the pod's own row says so, and
    // reddening its three members beside it would only repeat it louder.
    const down = { active: false };
    const member = unit("fadogen-app-php.service", "php", "a1b2c3d4", down);
    const pod = unit("fadogen-app-pod.service", "pod");
    expect(memberTone(member, pod)).toBe("failed");
    expect(memberTone(member, unit("fadogen-app-pod.service", "pod", "a1b2c3d4", down))).toBe(
      "inactive",
    );
    expect(memberTone(member, null)).toBe("inactive");
    // A running member reads running whatever its pod is doing.
    expect(memberTone(unit("fadogen-app-php.service", "php"), null)).toBe("active");
  });

  test("a Unit switched off on purpose is not a failure", () => {
    // The whole point of the desired state: a pod the developer switched
    // off is expected inactive, and so are the members its service drives
    // (review of PR #63).
    const off = { active: false, desiredActive: false };
    expect(unitTone(unit("s", "pod", "a1b2c3d4", off))).toBe("inactive");
    expect(unitTone(unit("s", "cache", "a1b2c3d4", off))).toBe("inactive");
  });
});

describe("the Units a project's panel shows", () => {
  test("lists its pod and then its members, in the observation's order", () => {
    const panel = projectUnitPanel(fullProject(), "a1b2c3d4", null);
    expect(panel.pod?.name).toBe("fadogen-app-pod.service");
    expect(panel.members.map(({ unit: member, role }) => [member.name, role])).toEqual([
      ["fadogen-app-php.service", "php"],
      ["fadogen-app-db.service", "database"],
      ["fadogen-app-cache.service", "cache"],
    ]);
  });

  test("a project with neither database nor cache lists PHP alone", () => {
    const observed = fullProject().slice(0, 2);
    const panel = projectUnitPanel(observed, "a1b2c3d4", null);
    expect(panel.pod?.name).toBe("fadogen-app-pod.service");
    expect(panel.members.map(({ role }) => role)).toEqual(["php"]);
  });

  test("never claims another project's Units", () => {
    const observed = [...fullProject("a1b2c3d4"), ...fullProject("e5f6a7b8")];
    const panel = projectUnitPanel(observed, "e5f6a7b8", null);
    expect(panel.members).toHaveLength(3);
    expect(
      [panel.pod, ...panel.members.map(({ unit: member }) => member)].every(
        (shown) => shown?.project?.identity === "e5f6a7b8",
      ),
    ).toBe(true);
  });

  test("shows nothing while the Machine observes nothing", () => {
    // A stopped Machine takes every row away: the pod line keeps its switch,
    // but an unobserved Unit has no state and no journal to offer.
    const panel = projectUnitPanel(null, "a1b2c3d4", null);
    expect(panel.pod).toBeNull();
    expect(panel.members).toEqual([]);
    expect(panel.openUnit).toBeNull();
  });

  test("a project that never deposited claims nothing, ghost included", () => {
    // A copy pinned to a deleted project's identity leaves this project
    // with no identity of its own in the observation: the ghost's still
    // running services belong to the ghost (review of PR #63).
    const panel = projectUnitPanel(fullProject("deadbeef"), null, null);
    expect(panel.pod).toBeNull();
    expect(panel.members).toEqual([]);
  });

  test("keeps an open journal while its Unit is observed", () => {
    const panel = projectUnitPanel(fullProject(), "a1b2c3d4", "fadogen-app-db.service");
    expect(panel.openUnit?.name).toBe("fadogen-app-db.service");
  });

  test("closes an open journal once its Unit stops being observed", () => {
    // The Machine stopped under an open panel: it must close, not turn into
    // a read error.
    const panel = projectUnitPanel(null, "a1b2c3d4", "fadogen-app-db.service");
    expect(panel.openUnit).toBeNull();
  });

  test("never opens the journal of a Unit that is not this project's", () => {
    const observed = [...fullProject("a1b2c3d4"), ...fullProject("e5f6a7b8")];
    const panel = projectUnitPanel(observed, "e5f6a7b8", "fadogen-network.service");
    expect(panel.openUnit).toBeNull();
  });
});

describe("the Units the dashboard shows", () => {
  test("keeps Fadogen's own and sends every project's away", () => {
    const observed = [catalogUnit("fadogen-network.service"), ...fullProject()];
    expect(catalogUnits(observed).map((kept) => kept.name)).toEqual(["fadogen-network.service"]);
  });

  test("shows nothing while the Machine observes nothing", () => {
    expect(catalogUnits(null)).toEqual([]);
  });
});

describe("opening one journal at a time", () => {
  test("a click opens the Unit clicked and closes the one it replaces", () => {
    expect(toggleOpenService(null, "fadogen-app-php.service")).toBe("fadogen-app-php.service");
    expect(toggleOpenService("fadogen-app-pod.service", "fadogen-app-php.service")).toBe(
      "fadogen-app-php.service",
    );
  });

  test("clicking the open one closes it", () => {
    expect(toggleOpenService("fadogen-app-php.service", "fadogen-app-php.service")).toBeNull();
  });
});
