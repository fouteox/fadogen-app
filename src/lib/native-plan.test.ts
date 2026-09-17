import { describe, expect, test } from "bun:test";
import type { NativeSwitchPlan } from "@/bindings";
import { isNativePlanEmpty, serviceLabel, sharedServiceLabel } from "./native-plan";

function plan(overrides: Partial<NativeSwitchPlan> = {}): NativeSwitchPlan {
  return { installs: [], envWrites: [], warnings: [], ...overrides };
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
