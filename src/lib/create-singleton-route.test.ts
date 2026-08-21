import { describe, expect, test } from "bun:test";
import { singletonServiceKeys } from "@/lib/query-keys";
import type { ServiceKey } from "@/lib/create-singleton-route";

// Compile-time guard: `ServiceKey` must admit only real singleton services and
// exclude the `all` key-array and the parameterized `logs` factory. With the
// previous `keyof typeof singletonServiceKeys` definition, both `"all"` and
// `"logs"` were assignable here, so this assignment would have type-checked —
// making the test red against the old, over-wide type.
type AssertExcludes<T, Excluded> = Excluded extends T ? never : true;
const _excludesAll: AssertExcludes<ServiceKey, "all"> = true;
const _excludesLogs: AssertExcludes<ServiceKey, "logs"> = true;
void _excludesAll;
void _excludesLogs;

describe("singleton service keys", () => {
  const serviceIds: ServiceKey[] = ["reverb", "garage", "typesense", "mailpit"];

  test("every service key resolves to a namespaced query key, with no unsafe fallback", () => {
    for (const id of serviceIds) {
      const factory = singletonServiceKeys[id];
      // A real service key is a zero-arg factory (not the `all` array nor the
      // `logs(serviceId)` factory), so no runtime cast/fallback is needed.
      expect(typeof factory).toBe("function");
      const key = factory();
      // The old fallback produced a bare `[serviceId]`; the real key is rooted
      // under the `singleton-services` namespace.
      expect(key[0]).toBe("singleton-services");
      expect(key).toContain(id);
    }
  });
});
