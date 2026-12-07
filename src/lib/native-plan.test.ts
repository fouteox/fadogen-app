import { describe, expect, test } from "bun:test";
import type { NativeSwitchPlan } from "@/bindings";
import {
  EMPTY_NATIVE_PLAN,
  isNativePlanEmpty,
  nativePlanActs,
  serviceLabel,
  sharedServiceLabel,
} from "./native-plan";

function plan(overrides: Partial<NativeSwitchPlan> = {}): NativeSwitchPlan {
  return { ...EMPTY_NATIVE_PLAN, ...overrides };
}

describe("isNativePlanEmpty", () => {
  test("a plan with nothing to say lets the switch go straight through", () => {
    expect(isNativePlanEmpty(plan())).toBe(true);
  });

  test("an install or a write has to be validated", () => {
    expect(
      isNativePlanEmpty(plan({ installs: [{ serviceType: "mariadb", major: "12", port: 3306 }] })),
    ).toBe(false);
    expect(
      isNativePlanEmpty(plan({ envWrites: [{ key: "DB_PORT", value: "3307", port: 3307 }] })),
    ).toBe(false);
  });

  test("a PHP version to install has to be validated", () => {
    expect(isNativePlanEmpty(plan({ phpInstall: "8.5" }))).toBe(false);
  });

  test("a blocked way back has to be seen", () => {
    expect(isNativePlanEmpty(plan({ blocked: { kind: "phpUnavailable", version: "9.0" } }))).toBe(
      false,
    );
    expect(isNativePlanEmpty(plan({ blocked: { kind: "phpEndOfLife", version: "8.1" } }))).toBe(
      false,
    );
  });

  test("a warning alone still has to be seen", () => {
    expect(
      isNativePlanEmpty(
        plan({
          warnings: [{ kind: "sharedServiceUnavailable", service: "typesense" }],
        }),
      ),
    ).toBe(false);
  });
});

describe("nativePlanActs", () => {
  test("a PHP version, a service or a write is something the confirmation does", () => {
    expect(nativePlanActs(plan({ phpInstall: "8.5" }))).toBe(true);
    expect(
      nativePlanActs(plan({ installs: [{ serviceType: "redis", major: "8", port: 6379 }] })),
    ).toBe(true);
    expect(
      nativePlanActs(plan({ envWrites: [{ key: "DB_PORT", value: "3307", port: 3307 }] })),
    ).toBe(true);
  });

  test("a warning or a block installs and writes nothing", () => {
    expect(nativePlanActs(plan())).toBe(false);
    expect(
      nativePlanActs(plan({ warnings: [{ kind: "sharedServiceUnavailable", service: "garage" }] })),
    ).toBe(false);
    expect(nativePlanActs(plan({ blocked: { kind: "phpUnavailable", version: "9.0" } }))).toBe(
      false,
    );
    expect(nativePlanActs(plan({ blocked: { kind: "phpEndOfLife", version: "8.1" } }))).toBe(false);
  });
});

describe("service labels", () => {
  test("each service is named the way its project names it", () => {
    expect(serviceLabel("mariadb")).toBe("MariaDB");
    expect(serviceLabel("mysql")).toBe("MySQL");
    expect(serviceLabel("postgresql")).toBe("PostgreSQL");
    expect(serviceLabel("redis")).toBe("Redis");
    expect(serviceLabel("valkey")).toBe("Valkey");
    expect(sharedServiceLabel("typesense")).toBe("Typesense");
    expect(sharedServiceLabel("garage")).toBe("Garage");
  });
});
